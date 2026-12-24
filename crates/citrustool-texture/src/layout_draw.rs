//! Draws a layout as the game would, in software: panes in order, parents before children, on a
//! canvas of the layout's size. What the game does at run time (filling images, setting strings)
//! is not guessed: the file's state shows. See `Layout::approximations` for what comes out only
//! near the game's picture.

use std::collections::HashMap;

use crate::bcfnt::Font;
use crate::combine::{combine, input};
use crate::layout::{
    Blend, Layout, Map, Material, Pane, PaneKind, Source, Surface, TextBox, Window, Wrap,
};
use crate::pica::Rgba;

/// The images and fonts a layout draws with, by their names in lower case.
#[derive(Debug, Clone, Default)]
pub struct Assets {
    pub images: HashMap<String, Rgba>,
    /// The texture file each image lies in: the layouts' own archive, a member of it, or an
    /// archive beside it.
    pub places: HashMap<String, String>,
    pub fonts: HashMap<String, Font>,
}

/// A drawn layout.
#[derive(Debug, Clone)]
pub struct Drawing {
    pub image: Rgba,
    /// For each pixel, the pane last drawn there, as an index + 1; 0 for none.
    pub owners: Vec<u32>,
    /// It took more work than a picture may take, and what remains was left out.
    pub cut_short: bool,
}

impl Drawing {
    /// The pane on top at a pixel.
    pub fn pane_at(&self, x: usize, y: usize) -> Option<usize> {
        if x >= self.image.width || y >= self.image.height {
            return None;
        }
        let owner = self.owners[y * self.image.width + x];
        (owner > 0).then(|| owner as usize - 1)
    }
}

impl Drawing {
    /// The image of the topmost shown picture pane whose quad covers pixel (`x`, `y`): the first
    /// map of its material. Text boxes, windows and fully clear panes are passed over. None
    /// outside the canvas, where no picture is, or when that picture has no image. Transparent
    /// parts of a picture's image count: this is about where it stands.
    pub fn image_at(&self, layout: &Layout, x: usize, y: usize) -> Option<String> {
        if x >= self.image.width || y >= self.image.height {
            return None;
        }
        let point = [x as f32 + 0.5, y as f32 + 0.5];
        let shown = shown_panes(layout);
        let corners = pane_corners(layout);
        let (_, surface) = layout
            .panes
            .iter()
            .enumerate()
            .rev()
            .filter(|&(i, _)| shown[i])
            .filter_map(|(i, p)| match &p.kind {
                PaneKind::Picture(s) => Some((i, s)),
                _ => None,
            })
            .find(|&(i, _)| inside(corners[i], point))?;
        let material = layout.materials.get(surface.material)?;
        material.maps.first().map(|m| m.image.clone())
    }
}

/// Whether each pane shows: it and all its parents are visible, and its alpha (with its
/// parent's, when it takes it, as `draw` reckons it) is above 0.
pub fn shown_panes(layout: &Layout) -> Vec<bool> {
    let mut visible = vec![true; layout.panes.len()];
    let mut alphas = vec![1.0f32; layout.panes.len()];
    for (i, p) in layout.panes.iter().enumerate() {
        let parent = p.parent.filter(|&q| q < i);
        visible[i] = p.visible && parent.is_none_or(|q| visible[q]);
        let own = f32::from(p.alpha) / 255.0;
        alphas[i] = match parent {
            Some(q) if p.alpha_from_parent => own * alphas[q],
            _ => own,
        };
    }
    visible
        .iter()
        .zip(&alphas)
        .map(|(&v, &a)| v && a > 0.0)
        .collect()
}

/// Whether `point` lies in the quad of corners top left, top right, bottom left, bottom right
/// (a parallelogram, as panes are drawn): on the same side of all four edges.
fn inside(c: [[f32; 2]; 4], point: [f32; 2]) -> bool {
    let ring = [c[0], c[1], c[3], c[2]];
    let mut sign = 0.0f32;
    for k in 0..4 {
        let (a, b) = (ring[k], ring[(k + 1) % 4]);
        let cross = (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0]);
        if !cross.is_finite() {
            return false;
        }
        if cross != 0.0 {
            if sign != 0.0 && cross.signum() != sign {
                return false;
            }
            sign = cross.signum();
        }
    }
    // a quad of no area holds nothing
    sign != 0.0
}

/// One pane for a table: what it is and where it stands, as the file says.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneRow {
    pub name: String,
    /// `PaneKind::word`: null, bounding, picture, text, window.
    pub kind: &'static str,
    pub parent: Option<String>,
    /// How many parents it has: 0 for the root.
    pub depth: usize,
    /// Its translation (x, y, z), relative to its parent, y upwards.
    pub position: [f32; 3],
    /// In degrees.
    pub rotate: [f32; 3],
    pub scale: [f32; 2],
    pub size: [f32; 2],
    pub alpha: u8,
    pub visible: bool,
    /// The material of a picture, text box or window's middle.
    pub material: Option<String>,
}

/// One material for a table.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialRow {
    pub name: String,
    /// Its maps' images, in order.
    pub textures: Vec<String>,
    /// What an image's darkest shows as (or the buffer's start, with stages).
    pub black: [u8; 4],
    /// The six constants.
    pub colors: [[u8; 4]; 6],
    pub blend: Option<Blend>,
    /// Combiner stages; 0 for the fixed black-to-white mix.
    pub stages: usize,
    /// How many panes use it (window frames included).
    pub panes: usize,
}

/// The layout's panes (in file order, parents first) and materials as table rows.
pub fn tables(layout: &Layout) -> (Vec<PaneRow>, Vec<MaterialRow>) {
    let mut uses = vec![0usize; layout.materials.len()];
    let mut depths: Vec<usize> = Vec::with_capacity(layout.panes.len());
    let mut panes = Vec::with_capacity(layout.panes.len());
    for (i, p) in layout.panes.iter().enumerate() {
        let parent = p.parent.filter(|&q| q < i);
        let depth = parent.map_or(0, |q| depths[q] + 1);
        depths.push(depth);
        let (material, frames): (Option<usize>, Vec<usize>) = match &p.kind {
            PaneKind::Picture(s) => (Some(s.material), Vec::new()),
            PaneKind::Text(t) => (Some(t.material), Vec::new()),
            PaneKind::Window(w) => (
                Some(w.content.material),
                w.frames.iter().map(|&(m, _)| m).collect(),
            ),
            PaneKind::Null | PaneKind::Bounding => (None, Vec::new()),
        };
        let mut used: Vec<usize> = material.into_iter().chain(frames).collect();
        used.sort_unstable();
        used.dedup();
        for m in used {
            if let Some(n) = uses.get_mut(m) {
                *n += 1;
            }
        }
        panes.push(PaneRow {
            name: p.name.clone(),
            kind: p.kind.word(),
            parent: parent.map(|q| layout.panes[q].name.clone()),
            depth,
            position: p.translate,
            rotate: p.rotate,
            scale: p.scale,
            size: p.size,
            alpha: p.alpha,
            visible: p.visible,
            material: material
                .and_then(|m| layout.materials.get(m))
                .map(|m| m.name.clone()),
        });
    }
    let materials = layout
        .materials
        .iter()
        .zip(uses)
        .map(|(m, panes)| MaterialRow {
            name: m.name.clone(),
            textures: m.maps.iter().map(|map| map.image.clone()).collect(),
            black: m.black,
            colors: m.colors,
            blend: m.blend,
            stages: m.stages.len(),
            panes,
        })
        .collect();
    (panes, materials)
}

/// Pixels a picture may touch: far above any game's layout, and a few seconds at most.
const BUDGET: u64 = 1 << 28;

type Matrix = [[f32; 4]; 3];

const IDENTITY: Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 4]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            if c == 3 {
                *v += a[r][3];
            }
        }
    }
    out
}

/// Place × turn (Z after Y after X) × scale.
fn local(p: &Pane) -> Matrix {
    let (sx, cx) = p.rotate[0].to_radians().sin_cos();
    let (sy, cy) = p.rotate[1].to_radians().sin_cos();
    let (sz, cz) = p.rotate[2].to_radians().sin_cos();
    let r = [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ];
    let mut m = IDENTITY;
    for (row, rr) in m.iter_mut().zip(&r) {
        row[0] = rr[0] * p.scale[0];
        row[1] = rr[1] * p.scale[1];
        row[2] = rr[2];
    }
    m[0][3] = p.translate[0];
    m[1][3] = p.translate[1];
    m[2][3] = p.translate[2];
    m
}

/// The pane's box in its own space, y upwards: left, top, right, bottom.
fn pane_box(origin: u8, size: [f32; 2]) -> [f32; 4] {
    let left = match origin % 3 {
        0 => 0.0,
        1 => -size[0] / 2.0,
        _ => -size[0],
    };
    let top = match origin / 3 {
        0 => 0.0,
        1 => size[1] / 2.0,
        _ => size[1],
    };
    [left, top, left + size[0], top - size[1]]
}

/// For each pane, its matrix to the layout's space.
fn world_matrices(layout: &Layout) -> Vec<Matrix> {
    let mut out: Vec<Matrix> = Vec::with_capacity(layout.panes.len());
    for p in &layout.panes {
        let m = local(p);
        let world = match p.parent.and_then(|i| out.get(i)) {
            Some(parent) => multiply(parent, &m),
            None => m,
        };
        out.push(world);
    }
    out
}

/// Each pane's four corners on the canvas, top left, top right, bottom left, bottom right.
pub fn pane_corners(layout: &Layout) -> Vec<[[f32; 2]; 4]> {
    world_matrices(layout)
        .iter()
        .zip(&layout.panes)
        .map(|(m, p)| {
            let [l, t, r, b] = pane_box(p.origin, p.size);
            [(l, t), (r, t), (l, b), (r, b)].map(|(x, y)| to_canvas(layout, m, x, y))
        })
        .collect()
}

fn to_canvas(layout: &Layout, m: &Matrix, x: f32, y: f32) -> [f32; 2] {
    [
        layout.width / 2.0 + m[0][0] * x + m[0][1] * y + m[0][3],
        layout.height / 2.0 - (m[1][0] * x + m[1][1] * y + m[1][3]),
    ]
}

fn unit(c: [u8; 4]) -> [f32; 4] {
    c.map(|v| f32::from(v) / 255.0)
}

fn wrap_coord(v: f32, wrap: Wrap) -> f32 {
    match wrap {
        Wrap::Clamp => v.clamp(0.0, 1.0),
        Wrap::Repeat => v.rem_euclid(1.0),
        Wrap::Mirror => {
            let m = v.rem_euclid(2.0);
            if m > 1.0 { 2.0 - m } else { m }
        }
    }
}

fn texel(image: &Rgba, x: i64, y: i64, wrap: [Wrap; 2]) -> [f32; 4] {
    let at = |v: i64, size: usize, w: Wrap| -> usize {
        let n = size as i64;
        (match w {
            Wrap::Clamp => v.clamp(0, n - 1),
            Wrap::Repeat => v.rem_euclid(n),
            Wrap::Mirror => {
                let m = v.rem_euclid(2 * n);
                if m >= n { 2 * n - 1 - m } else { m }
            }
        }) as usize
    };
    unit(image.get(at(x, image.width, wrap[0]), at(y, image.height, wrap[1])))
}

fn sample(image: &Rgba, map: &Map, u: f32, v: f32) -> [f32; 4] {
    let (u, v) = (wrap_coord(u, map.wrap[0]), wrap_coord(v, map.wrap[1]));
    let (x, y) = (u * image.width as f32, v * image.height as f32);
    if !map.smooth {
        return texel(image, x as i64, y as i64, map.wrap);
    }
    let (x, y) = (x - 0.5, y - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let a = texel(image, x0, y0, map.wrap);
    let b = texel(image, x0 + 1, y0, map.wrap);
    let c = texel(image, x0, y0 + 1, map.wrap);
    let d = texel(image, x0 + 1, y0 + 1, map.wrap);
    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        out[i] = top + (bottom - top) * fy;
    }
    out
}

/// What a material gives for a fragment.
fn shade(m: &Material, maps: &[[f32; 4]], primary: [f32; 4]) -> [f32; 4] {
    if m.stages.is_empty() {
        let Some(&tex) = maps.first() else {
            let white = unit(m.colors[0]);
            return [
                white[0] * primary[0],
                white[1] * primary[1],
                white[2] * primary[2],
                white[3] * primary[3],
            ];
        };
        if m.texture_only {
            return [tex[0], tex[1], tex[2], tex[3] * primary[3]];
        }
        let (black, white) = (unit(m.black), unit(m.colors[0]));
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = (black[i] + (white[i] - black[i]) * tex[i]) * primary[i];
        }
        return out;
    }
    let mut previous = [0.0; 4];
    let mut buffer = unit(m.black);
    let mut next_buffer = buffer;
    for s in &m.stages {
        let value = |source: Source, constant: usize| match source {
            Source::Map(i) => maps
                .get(usize::from(i))
                .copied()
                .unwrap_or([0.0, 0.0, 0.0, 1.0]),
            Source::Constant => unit(m.colors[constant]),
            Source::Primary => primary,
            Source::Previous => previous,
            Source::PreviousBuffer => buffer,
        };
        let color = |i: usize| {
            input(
                value(s.color_sources[i], s.color_constant),
                s.color_operands[i],
                false,
            )
        };
        let (a, b, c) = (color(0), color(1), color(2));
        let mut out = [0.0; 4];
        for i in 0..3 {
            out[i] = (combine(s.color_combine, a[i], b[i], c[i]) * s.color_scale).clamp(0.0, 1.0);
        }
        let alpha = |i: usize| {
            input(
                value(s.alpha_sources[i], s.alpha_constant),
                s.alpha_operands[i],
                true,
            )[0]
        };
        out[3] = (combine(s.alpha_combine, alpha(0), alpha(1), alpha(2)) * s.alpha_scale)
            .clamp(0.0, 1.0);
        buffer = next_buffer;
        if s.color_to_buffer {
            next_buffer[..3].copy_from_slice(&out[..3]);
        }
        if s.alpha_to_buffer {
            next_buffer[3] = out[3];
        }
        previous = out;
    }
    previous
}

fn passes_test(m: &Material, alpha: f32) -> bool {
    let Some((test, reference)) = m.alpha_test else {
        return true;
    };
    match test {
        0 => false,
        1 => alpha < reference,
        2 => alpha <= reference,
        3 => alpha == reference,
        4 => alpha != reference,
        5 => alpha >= reference,
        6 => alpha > reference,
        _ => true,
    }
}

/// A blend factor: the same number means the other side's colour for sources and targets.
fn factor(f: u8, is_source: bool, src: [f32; 4], dst: [f32; 4]) -> [f32; 3] {
    let other = if is_source { dst } else { src };
    match f {
        0 => [0.0; 3],
        1 => [1.0; 3],
        2 => [other[0], other[1], other[2]],
        3 => [1.0 - other[0], 1.0 - other[1], 1.0 - other[2]],
        4 => [src[3]; 3],
        5 => [1.0 - src[3]; 3],
        6 => [dst[3]; 3],
        7 => [1.0 - dst[3]; 3],
        _ => [1.0; 3],
    }
}

/// Puts `src` (straight alpha) on `dst` (colour already counted by its alpha).
fn put(dst: &mut [f32; 4], src: [f32; 4], blend: Option<Blend>) {
    let Some(b) = blend else {
        for i in 0..3 {
            dst[i] = src[i] * src[3] + dst[i] * (1.0 - src[3]);
        }
        dst[3] = src[3] + dst[3] * (1.0 - src[3]);
        return;
    };
    if b.op == 0 {
        *dst = [src[0] * src[3], src[1] * src[3], src[2] * src[3], src[3]];
        return;
    }
    let (fs, fd) = (
        factor(b.source, true, src, *dst),
        factor(b.target, false, src, *dst),
    );
    for i in 0..3 {
        let (s, d) = (src[i] * fs[i], dst[i] * fd[i]);
        dst[i] = match b.op {
            2 => s - d,
            3 => d - s,
            _ => s + d,
        }
        .clamp(0.0, 1.0);
    }
    dst[3] = src[3] + dst[3] * (1.0 - src[3]);
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 4]>,
    owners: Vec<u32>,
}

/// A rectangle in a pane's space with what lies across it.
struct Quad {
    /// Corners in the pane's space: top left, top right, bottom left, bottom right.
    corners: [[f32; 2]; 4],
    colors: [[f32; 4]; 4],
    /// Per UV set.
    uvs: Vec<[[f32; 2]; 4]>,
}

fn mix4(c: &[[f32; 4]; 4], s: f32, t: f32) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (i, v) in out.iter_mut().enumerate() {
        let top = c[0][i] + (c[1][i] - c[0][i]) * s;
        let bottom = c[2][i] + (c[3][i] - c[2][i]) * s;
        *v = top + (bottom - top) * t;
    }
    out
}

fn mix_uv(c: &[[f32; 2]; 4], s: f32, t: f32) -> [f32; 2] {
    let top = [
        c[0][0] + (c[1][0] - c[0][0]) * s,
        c[0][1] + (c[1][1] - c[0][1]) * s,
    ];
    let bottom = [
        c[2][0] + (c[3][0] - c[2][0]) * s,
        c[2][1] + (c[3][1] - c[2][1]) * s,
    ];
    [
        top[0] + (bottom[0] - top[0]) * t,
        top[1] + (bottom[1] - top[1]) * t,
    ]
}

/// Calls `f(canvas index, s, t)` for each pixel a parallelogram covers.
fn each_pixel(
    canvas_size: (usize, usize),
    corners: [[f32; 2]; 4],
    mut f: impl FnMut(usize, f32, f32),
) {
    let (w, h) = canvas_size;
    let [a, b, c, _] = corners;
    let (ex, ey) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let det = ex[0] * ey[1] - ex[1] * ey[0];
    if det.abs() < 1e-6 || !det.is_finite() {
        return;
    }
    let xs = corners.map(|p| p[0]);
    let ys = corners.map(|p| p[1]);
    let bound = |v: &[f32; 4], max: usize| -> (usize, usize) {
        let lo = v.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        (
            lo.floor().clamp(0.0, max as f32) as usize,
            hi.ceil().clamp(0.0, max as f32) as usize,
        )
    };
    let (x0, x1) = bound(&xs, w);
    let (y0, y1) = bound(&ys, h);
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]);
            let s = (px * ey[1] - py * ey[0]) / det;
            let t = (py * ex[0] - px * ex[1]) / det;
            if (0.0..1.0).contains(&s) && (0.0..1.0).contains(&t) {
                f(y * w + x, s, t);
            }
        }
    }
}

struct Painter<'a> {
    layout: &'a Layout,
    assets: &'a Assets,
    budget: u64,
    cut_short: bool,
    canvas: Canvas,
}

impl Painter<'_> {
    /// Takes the pixels a shape reaches from the budget; false when they are not there.
    fn spend(&mut self, corners: &[[f32; 2]; 4]) -> bool {
        let reach = |values: [f32; 4], max: usize| {
            let lo = values
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min)
                .max(0.0);
            let hi = values.iter().copied().fold(0.0, f32::max).min(max as f32);
            (hi - lo).max(0.0) as u64 + 1
        };
        let cost = reach(corners.map(|p| p[0]), self.canvas.width)
            * reach(corners.map(|p| p[1]), self.canvas.height);
        if self.cut_short || cost > self.budget {
            self.cut_short = true;
            return false;
        }
        self.budget -= cost;
        true
    }

    fn quad(&mut self, index: usize, m: &Matrix, material: usize, alpha: f32, q: &Quad) {
        let Some(mat) = self.layout.materials.get(material) else {
            return;
        };
        if alpha <= 0.0 && mat.blend.is_none_or(|b| b.op != 0) {
            return;
        }
        let corners = q.corners.map(|p| to_canvas(self.layout, m, p[0], p[1]));
        if !self.spend(&corners) {
            return;
        }
        let images: Vec<Option<&Rgba>> = mat
            .maps
            .iter()
            .map(|map| self.assets.images.get(&map.image.to_ascii_lowercase()))
            .collect();
        let transforms: Vec<([f32; 4], [f32; 2])> = mat
            .transforms
            .iter()
            .map(|t| {
                let (sin, cos) = t.rotate.to_radians().sin_cos();
                (
                    [
                        t.scale[0] * cos,
                        -t.scale[1] * sin,
                        t.scale[0] * sin,
                        t.scale[1] * cos,
                    ],
                    t.translate,
                )
            })
            .collect();
        let size = (self.canvas.width, self.canvas.height);
        let canvas = &mut self.canvas;
        let mut tex = [[0.0f32; 4]; 4];
        each_pixel(size, corners, |at, s, t| {
            for (i, map) in mat.maps.iter().enumerate().take(4) {
                let set = mat.coordinates.get(i).copied().unwrap_or(0) as usize;
                let uv = q
                    .uvs
                    .get(set)
                    .or(q.uvs.first())
                    .map_or([s, t], |c| mix_uv(c, s, t));
                let uv = match transforms.get(i) {
                    Some((r, move_by)) => {
                        let (u, v) = (uv[0] - 0.5, uv[1] - 0.5);
                        [
                            r[0] * u + r[1] * v + 0.5 + move_by[0],
                            r[2] * u + r[3] * v + 0.5 + move_by[1],
                        ]
                    }
                    None => uv,
                };
                tex[i] = match images[i] {
                    Some(image) => sample(image, map, uv[0], uv[1]),
                    None => [1.0, 0.0, 1.0, 1.0],
                };
            }
            let primary = mix4(&q.colors, s, t);
            let mut out = shade(mat, &tex[..mat.maps.len().min(4)], primary);
            if !passes_test(mat, out[3]) {
                return;
            }
            out[3] *= alpha;
            put(&mut canvas.pixels[at], out, mat.blend);
            if out[3] > 0.02 {
                canvas.owners[at] = index as u32 + 1;
            }
        });
    }

    fn surface(&mut self, index: usize, m: &Matrix, alpha: f32, s: &Surface, area: [f32; 4]) {
        let [l, t, r, b] = area;
        self.quad(
            index,
            m,
            s.material,
            alpha,
            &Quad {
                corners: [[l, t], [r, t], [l, b], [r, b]],
                colors: s.colors.map(unit),
                uvs: s.uvs.clone(),
            },
        );
    }

    fn window(&mut self, index: usize, m: &Matrix, alpha: f32, w: &Window, area: [f32; 4]) {
        let [l, t, r, b] = area;
        let [il, ir, it, ib] = w.inflate;
        let frame_size = |material: usize| -> (f32, f32) {
            self.layout
                .materials
                .get(material)
                .and_then(|m| m.maps.first())
                .and_then(|map| self.assets.images.get(&map.image.to_ascii_lowercase()))
                .map_or((0.0, 0.0), |i| (i.width as f32, i.height as f32))
        };
        let corner = |i: usize| {
            w.frames
                .get(i)
                .or(w.frames.first())
                .copied()
                .unwrap_or((0, 0))
        };
        // the corners: with one frame the same one mirrored
        let flips: [u8; 4] = if w.frames.len() == 1 {
            [corner(0).1, 1, 2, 4]
        } else {
            [corner(0).1, corner(1).1, corner(2).1, corner(3).1]
        };
        let mats: Vec<usize> = (0..4).map(|i| corner(i).0).collect();
        let sizes: Vec<(f32, f32)> = mats.iter().map(|&i| frame_size(i)).collect();
        self.surface(
            index,
            m,
            alpha,
            &w.content,
            [
                l + sizes[0].0 - il,
                t - sizes[0].1 + it,
                r - sizes[3].0 + ir,
                b + sizes[3].1 - ib,
            ],
        );
        if w.frames.is_empty() {
            return;
        }
        // a frame takes the middle's colours
        let colors = w.content.colors.map(unit);
        let piece =
            |this: &mut Self, material: usize, flip: u8, rect: [f32; 4], reach: [f32; 2]| {
                let [x0, y0, x1, y1] = rect;
                let uv = flipped(flip, reach);
                this.quad(
                    index,
                    m,
                    material,
                    alpha,
                    &Quad {
                        corners: [[x0, y0], [x1, y0], [x0, y1], [x1, y1]],
                        colors,
                        uvs: vec![uv],
                    },
                );
            };
        if w.frames.len() >= 8 {
            for (i, rect) in [
                [l, t, l + sizes[0].0, t - sizes[0].1],
                [r - sizes[1].0, t, r, t - sizes[1].1],
                [l, b + sizes[2].1, l + sizes[2].0, b],
                [r - sizes[3].0, b + sizes[3].1, r, b],
            ]
            .into_iter()
            .enumerate()
            {
                piece(self, mats[i], flips[i], rect, [1.0, 1.0]);
            }
            for (i, rect) in [
                [l, t - sizes[0].1, l + sizes[0].0, b + sizes[2].1],
                [r - sizes[1].0, t - sizes[1].1, r, b + sizes[3].1],
                [l + sizes[0].0, t, r - sizes[1].0, t - sizes[0].1],
                [l + sizes[2].0, b + sizes[2].1, r - sizes[3].0, b],
            ]
            .into_iter()
            .enumerate()
            {
                let (material, flip) = w.frames[4 + i];
                piece(self, material, flip, rect, [1.0, 1.0]);
            }
            return;
        }
        // one or four frames: a pinwheel, each piece running along its side to the next corner
        for (i, rect) in [
            [l, t, r - sizes[1].0, t - sizes[0].1],
            [r - sizes[1].0, t, r, b + sizes[3].1],
            [l, t - sizes[0].1, l + sizes[2].0, b],
            [l + sizes[2].0, b + sizes[3].1, r, b],
        ]
        .into_iter()
        .enumerate()
        {
            let (fw, fh) = sizes[i];
            if fw <= 0.0 || fh <= 0.0 {
                continue;
            }
            let reach = [
                (rect[2] - rect[0]).abs() / fw,
                (rect[1] - rect[3]).abs() / fh,
            ];
            piece(self, mats[i], flips[i], rect, reach);
        }
    }

    fn text(&mut self, index: usize, m: &Matrix, alpha: f32, b: &TextBox, area: [f32; 4]) {
        let Some(font) = self
            .layout
            .fonts
            .get(b.font)
            .and_then(|n| self.assets.fonts.get(&n.to_ascii_lowercase()))
        else {
            return;
        };
        let height = f32::from(font.height).max(1.0);
        let scale_y = b.font_size[1] / height;
        let scale_x = b.font_size[0] / f32::from(font.cell_width).max(1.0);
        let step = b.font_size[1] + b.line_space;
        let lines: Vec<&[u16]> = b.string.split(|&u| u == u16::from(b'\n')).collect();
        let width_of = |line: &[u16]| -> f32 {
            line.iter()
                .map(|&u| f32::from(font.widths(font.glyph(u)).advance) * scale_x + b.char_space)
                .sum::<f32>()
        };
        let block_width = lines.iter().map(|l| width_of(l)).fold(0.0, f32::max);
        let block_height = step * lines.len() as f32 - b.line_space;
        let [l, t, r, bottom] = area;
        let across = b.block_origin % 3;
        let block_left = match across {
            0 => l,
            1 => (l + r - block_width) / 2.0,
            _ => r - block_width,
        };
        let block_top = match b.block_origin / 3 {
            0 => t,
            1 => (t + bottom + block_height) / 2.0,
            _ => bottom + block_height,
        };
        let align = if b.line_align == 0 {
            across + 1
        } else {
            b.line_align
        };
        let (top, low) = (unit(b.top), unit(b.bottom));
        let size = (self.canvas.width, self.canvas.height);
        for (row, line) in lines.iter().enumerate() {
            let line_width = width_of(line);
            let mut x = block_left
                + match align {
                    2 => (block_width - line_width) / 2.0,
                    3 => block_width - line_width,
                    _ => 0.0,
                };
            let y = block_top - step * row as f32;
            for &unit_ in *line {
                let glyph = font.glyph(unit_);
                let w = font.widths(glyph);
                let Some((sheet, cx, cy)) = font.cell(glyph) else {
                    continue;
                };
                let gx = x + f32::from(w.left) * scale_x;
                let gw = f32::from(w.glyph) * scale_x;
                let gh = f32::from(font.cell_height) * scale_y;
                let corners = [[gx, y], [gx + gw, y], [gx, y - gh], [gx + gw, y - gh]]
                    .map(|p| to_canvas(self.layout, m, p[0], p[1]));
                if !self.spend(&corners) {
                    return;
                }
                let canvas = &mut self.canvas;
                let (glyph_w, cell_h) = (f32::from(w.glyph), f32::from(font.cell_height));
                each_pixel(size, corners, |at, s, t| {
                    let tx = cx + (s * glyph_w) as usize;
                    let ty = cy + (t * cell_h) as usize;
                    if tx >= sheet.width || ty >= sheet.height {
                        return;
                    }
                    let a = f32::from(sheet.get(tx, ty)[3]) / 255.0;
                    let mut out = [0.0; 4];
                    for i in 0..4 {
                        out[i] = top[i] + (low[i] - top[i]) * t;
                    }
                    out[3] *= a * alpha;
                    if out[3] > 0.0 {
                        put(&mut canvas.pixels[at], out, None);
                    }
                    if out[3] > 0.02 {
                        canvas.owners[at] = index as u32 + 1;
                    }
                });
                x += f32::from(w.advance) * scale_x + b.char_space;
            }
        }
    }
}

/// The UV corners of a piece of frame, flipped; `reach` is how far along the image it runs.
fn flipped(flip: u8, reach: [f32; 2]) -> [[f32; 2]; 4] {
    let [u, v] = reach;
    let plain = [[0.0, 0.0], [u, 0.0], [0.0, v], [u, v]];
    match flip {
        1 => plain.map(|p| [1.0 - p[0], p[1]]),
        2 => plain.map(|p| [p[0], 1.0 - p[1]]),
        3 => [[0.0, v], [0.0, 0.0], [u, v], [u, 0.0]],
        4 => plain.map(|p| [1.0 - p[0], 1.0 - p[1]]),
        5 => [[u, 0.0], [u, v], [0.0, 0.0], [0.0, v]],
        _ => plain,
    }
}

/// Draws `layout`. Panes under an invisible parent stay away.
pub fn draw(layout: &Layout, assets: &Assets) -> Drawing {
    draw_within(layout, assets, BUDGET)
}

/// Draws `layout` touching at most `budget` pixels.
pub fn draw_within(layout: &Layout, assets: &Assets, budget: u64) -> Drawing {
    let (width, height) = (
        layout.width.max(1.0) as usize,
        layout.height.max(1.0) as usize,
    );
    let mut painter = Painter {
        layout,
        assets,
        budget,
        cut_short: false,
        canvas: Canvas {
            width,
            height,
            pixels: vec![[0.0; 4]; width * height],
            owners: vec![0; width * height],
        },
    };
    let matrices = world_matrices(layout);
    let mut shown = vec![true; layout.panes.len()];
    let mut alphas = vec![1.0f32; layout.panes.len()];
    for (i, p) in layout.panes.iter().enumerate() {
        let parent = p.parent.filter(|&q| q < i);
        shown[i] = p.visible && parent.is_none_or(|q| shown[q]);
        let own = f32::from(p.alpha) / 255.0;
        alphas[i] = match parent {
            Some(q) if p.alpha_from_parent => own * alphas[q],
            _ => own,
        };
        if !shown[i] {
            continue;
        }
        let area = pane_box(p.origin, p.size);
        match &p.kind {
            PaneKind::Picture(s) => painter.surface(i, &matrices[i], alphas[i], s, area),
            PaneKind::Window(w) => painter.window(i, &matrices[i], alphas[i], w, area),
            PaneKind::Text(t) => painter.text(i, &matrices[i], alphas[i], t, area),
            PaneKind::Null | PaneKind::Bounding => {}
        }
    }
    let cut_short = painter.cut_short;
    let canvas = painter.canvas;
    let mut image = Rgba::new(width, height);
    for (out, p) in image.pixels.iter_mut().zip(&canvas.pixels) {
        let a = p[3].clamp(0.0, 1.0);
        let c = |v: f32| {
            if a > 0.0 {
                ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                0
            }
        };
        *out = [c(p[0]), c(p[1]), c(p[2]), (a * 255.0).round() as u8];
    }
    Drawing {
        image,
        owners: canvas.owners,
        cut_short,
    }
}

impl Layout {
    /// What this layout's picture only comes near: one line each.
    pub fn approximations(&self, assets: &Assets) -> Vec<String> {
        let mut out = Vec::new();
        let several = self
            .materials
            .iter()
            .filter(|m| m.stages.is_empty() && !m.texture_only && m.maps.len() > 1)
            .count();
        if several > 0 {
            out.push(format!(
                "{several} material(s) with several images and no stages show the first image"
            ));
        }
        let missing: Vec<&str> = self
            .fonts
            .iter()
            .filter(|f| !assets.fonts.contains_key(&f.to_ascii_lowercase()))
            .map(String::as_str)
            .collect();
        if !missing.is_empty()
            && self
                .panes
                .iter()
                .any(|p| matches!(p.kind, PaneKind::Text(_)))
        {
            out.push(format!(
                "text boxes with a font the project does not hold stay empty: {}",
                missing.join(", ")
            ));
        }
        let turned = self
            .panes
            .iter()
            .filter(|p| p.rotate[0] != 0.0 || p.rotate[1] != 0.0)
            .count();
        if turned > 0 {
            out.push(format!(
                "{turned} pane(s) turned in depth are drawn without perspective"
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use crate::testing::{TestKind, TestMaterial, TestPane, font_bytes, layout_bytes};

    fn solid(width: usize, height: usize, c: [u8; 4]) -> Rgba {
        let mut i = Rgba::new(width, height);
        i.pixels.fill(c);
        i
    }

    fn drawn(materials: &[TestMaterial], root: &TestPane, assets: &Assets) -> Drawing {
        let bytes = layout_bytes(
            [20.0, 20.0],
            &["a.bclim", "b.bclim"],
            &["f.bcfnt"],
            materials,
            root,
        );
        draw(&layout::read(&bytes).unwrap(), assets)
    }

    fn root() -> TestPane {
        TestPane::new("root", TestKind::Null, [20.0, 20.0])
    }

    fn at(d: &Drawing, x: usize, y: usize) -> [u8; 4] {
        d.image.get(x, y)
    }

    fn one(p: TestPane) -> TestPane {
        let mut r = root();
        r.children.push(p);
        r
    }

    #[test]
    fn a_picture_stands_at_its_place_with_y_upwards() {
        let mut p = TestPane::picture("p", [4.0, 4.0]);
        p.translate = [5.0, 5.0, 0.0];
        let d = drawn(&[TestMaterial::plain("m")], &one(p), &Assets::default());
        // centre (10, 10) + (5, up 5) = (15, 5)
        assert_eq!(at(&d, 15, 5), [255; 4]);
        assert_eq!(at(&d, 12, 12)[3], 0);
        assert_eq!(at(&d, 15, 15)[3], 0);
    }

    #[test]
    fn origin_says_which_point_stands_at_the_place() {
        let mut p = TestPane::picture("p", [4.0, 4.0]);
        p.origin = 0;
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(p.clone()),
            &Assets::default(),
        );
        assert_eq!(at(&d, 11, 11), [255; 4], "top left at the centre");
        assert_eq!(at(&d, 9, 9)[3], 0);
        p.origin = 8;
        let d = drawn(&[TestMaterial::plain("m")], &one(p), &Assets::default());
        assert_eq!(at(&d, 8, 8), [255; 4], "bottom right at the centre");
        assert_eq!(at(&d, 11, 11)[3], 0);
    }

    #[test]
    fn a_parent_turns_and_scales_its_children() {
        let mut parent = TestPane::new("n", TestKind::Null, [1.0, 1.0]);
        parent.rotate = [0.0, 0.0, 90.0];
        parent.scale = [2.0, 2.0];
        let mut child = TestPane::picture("c", [2.0, 2.0]);
        child.translate = [3.0, 0.0, 0.0];
        parent.children.push(child);
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(parent),
            &Assets::default(),
        );
        // (3, 0) scaled to (6, 0), turned to (0, 6): up from the centre
        assert_eq!(at(&d, 10, 4), [255; 4]);
        assert_eq!(at(&d, 16, 10)[3], 0);
    }

    #[test]
    fn an_invisible_parent_hides_its_children() {
        let mut parent = TestPane::new("n", TestKind::Null, [1.0, 1.0]);
        parent.flags = 0;
        parent.children.push(TestPane::picture("c", [4.0, 4.0]));
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(parent),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10)[3], 0);
    }

    #[test]
    fn alpha_comes_from_a_parent_only_when_flagged() {
        let mut parent = TestPane::new("n", TestKind::Null, [1.0, 1.0]);
        parent.alpha = 0;
        parent.children.push(TestPane::picture("c", [4.0, 4.0]));
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(parent.clone()),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10)[3], 255);
        parent.children[0].flags = 3;
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(parent),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10)[3], 0);
    }

    #[test]
    fn an_image_runs_between_black_and_white_and_takes_the_corners() {
        let mut m = TestMaterial::with_image("m", 0);
        m.black = [10, 20, 30, 255];
        m.colors[0] = [110, 120, 130, 255];
        let mut assets = Assets::default();
        assets
            .images
            .insert("a.bclim".into(), solid(8, 8, [128, 128, 128, 255]));
        let mut p = TestPane::picture("p", [20.0, 20.0]);
        p.kind = TestKind::Picture {
            material: 0,
            colors: [[255, 255, 255, 255]; 4],
        };
        let d = drawn(&[m.clone()], &one(p.clone()), &assets);
        let c = at(&d, 10, 10);
        assert_eq!((c[0], c[1], c[2]), (60, 70, 80));
        p.kind = TestKind::Picture {
            material: 0,
            colors: [[0, 0, 0, 255]; 4],
        };
        let d = drawn(&[m], &one(p), &assets);
        assert_eq!(at(&d, 10, 10), [0, 0, 0, 255]);
    }

    #[test]
    fn texture_only_ignores_the_colours() {
        let mut m = TestMaterial::with_image("m", 0);
        m.black = [255, 0, 0, 255];
        m.colors[0] = [0, 255, 0, 255];
        m.texture_only = true;
        let mut assets = Assets::default();
        assets
            .images
            .insert("a.bclim".into(), solid(8, 8, [1, 2, 3, 255]));
        let d = drawn(&[m], &one(TestPane::picture("p", [20.0, 20.0])), &assets);
        assert_eq!(at(&d, 10, 10), [1, 2, 3, 255]);
    }

    #[test]
    fn a_missing_image_is_magenta_and_draws_nothing_else_wrong() {
        let d = drawn(
            &[TestMaterial::with_image("m", 0)],
            &one(TestPane::picture("p", [20.0, 20.0])),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10), [255, 0, 255, 255]);
    }

    #[test]
    fn stages_mix_as_they_say() {
        // modulate the map (source 0) with the second constant; alpha from the map
        let mut m = TestMaterial::with_image("m", 0);
        m.colors[1] = [128, 128, 128, 255];
        m.stages.push([
            0x40, 0x04, 0x00, 0x01, 0x40, 0x04, 0x00, 0x00, 0x22, 0, 0, 0,
        ]);
        let mut assets = Assets::default();
        assets
            .images
            .insert("a.bclim".into(), solid(8, 8, [255, 0, 100, 200]));
        let d = drawn(&[m], &one(TestPane::picture("p", [20.0, 20.0])), &assets);
        let c = at(&d, 10, 10);
        assert_eq!(c[3], 200);
        assert_eq!((c[0], c[1]), (128, 0));
    }

    #[test]
    fn multiply_blending_darkens() {
        let white = TestMaterial::plain("w");
        let mut dark = TestMaterial::plain("d");
        dark.colors[0] = [128, 128, 128, 255];
        dark.blend = Some([1, 0, 2, 0]);
        let mut r = root();
        r.children.push(TestPane::picture("under", [20.0, 20.0]));
        let mut over = TestPane::picture("over", [20.0, 20.0]);
        over.kind = TestKind::Picture {
            material: 1,
            colors: [[255; 4]; 4],
        };
        r.children.push(over);
        let d = drawn(&[white, dark], &r, &Assets::default());
        assert_eq!(at(&d, 10, 10)[0], 128);
    }

    #[test]
    fn an_alpha_test_drops_what_fails() {
        let mut m = TestMaterial::plain("m");
        m.alpha_test = Some((0, 0.0));
        let d = drawn(
            &[m],
            &one(TestPane::picture("p", [20.0, 20.0])),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10)[3], 0);
    }

    #[test]
    fn repeat_and_mirror_read_past_the_image() {
        let mut image = Rgba::new(2, 1);
        image.pixels = vec![[255, 0, 0, 255], [0, 0, 255, 255]];
        let map = |wrap| Map {
            image: String::new(),
            wrap: [wrap, Wrap::Clamp],
            smooth: false,
        };
        assert_eq!(sample(&image, &map(Wrap::Repeat), 1.25, 0.0)[0], 1.0);
        assert_eq!(sample(&image, &map(Wrap::Mirror), 1.25, 0.0)[2], 1.0);
        assert_eq!(sample(&image, &map(Wrap::Clamp), 1.25, 0.0)[2], 1.0);
    }

    #[test]
    fn windows_of_each_frame_count_cover_their_box() {
        for frames in [vec![(0, 0)], vec![(0, 0); 4], vec![(0, 0); 8]] {
            let mut assets = Assets::default();
            assets
                .images
                .insert("a.bclim".into(), solid(4, 4, [255; 4]));
            let w = TestPane::new(
                "w",
                TestKind::Window {
                    material: 1,
                    frames,
                },
                [16.0, 16.0],
            );
            let d = drawn(
                &[
                    TestMaterial::with_image("frame", 0),
                    TestMaterial::plain("mid"),
                ],
                &one(w),
                &assets,
            );
            for (x, y) in [
                (2, 2),
                (17, 2),
                (2, 17),
                (17, 17),
                (10, 2),
                (2, 10),
                (10, 10),
            ] {
                assert_eq!(at(&d, x, y)[3], 255, "at {x},{y}");
            }
            assert_eq!(at(&d, 1, 1)[3], 0);
        }
    }

    #[test]
    fn text_needs_its_font_and_stays_in_its_place() {
        let text = TestPane::new(
            "t",
            TestKind::Text {
                material: 0,
                font: 0,
                string: vec![0x41, 0x41],
                size: [7.0, 7.0],
            },
            [20.0, 20.0],
        );
        let materials = [TestMaterial::plain("m")];
        let d = drawn(&materials, &one(text.clone()), &Assets::default());
        assert_eq!(at(&d, 10, 10)[3], 0, "no font, no text");
        let mut assets = Assets::default();
        assets.fonts.insert(
            "f.bcfnt".into(),
            crate::bcfnt::read(&font_bytes(0x41)).unwrap(),
        );
        let d = drawn(&materials, &one(text), &assets);
        // two 8-wide glyphs centred: 2 to 18 across, 6.5 to 13.5 down
        assert_eq!(at(&d, 5, 10)[3], 255);
        assert_eq!(at(&d, 13, 10)[3], 255);
        assert_eq!(at(&d, 5, 2)[3], 0);
        assert_eq!(at(&d, 19, 10)[3], 0);
    }

    #[test]
    fn the_owner_of_a_pixel_is_the_pane_on_top_that_shows() {
        let mut r = root();
        let under = TestPane::picture("under", [20.0, 20.0]);
        let mut clear = TestPane::picture("clear", [20.0, 20.0]);
        clear.alpha = 0;
        r.children.push(under);
        r.children.push(clear);
        r.children
            .push(TestPane::new("box", TestKind::Bounding, [20.0, 20.0]));
        let d = drawn(&[TestMaterial::plain("m")], &r, &Assets::default());
        assert_eq!(d.pane_at(10, 10), Some(1));
        assert_eq!(d.pane_at(99, 10), None);
    }

    #[test]
    fn corners_follow_the_tree() {
        let mut p = TestPane::picture("p", [4.0, 2.0]);
        p.translate = [1.0, 1.0, 0.0];
        let bytes = layout_bytes([20.0, 20.0], &[], &[], &[TestMaterial::plain("m")], &one(p));
        let c = pane_corners(&layout::read(&bytes).unwrap());
        assert_eq!(c[1][0], [9.0, 8.0]);
        assert_eq!(c[1][3], [13.0, 10.0]);
    }

    #[test]
    fn a_pane_of_no_size_or_wild_values_draws_nothing_and_does_not_hang() {
        let mut p = TestPane::picture("p", [0.0, 0.0]);
        let d = drawn(
            &[TestMaterial::plain("m")],
            &one(p.clone()),
            &Assets::default(),
        );
        assert_eq!(at(&d, 10, 10)[3], 0);
        p.size = [f32::NAN, f32::INFINITY];
        let _ = drawn(
            &[TestMaterial::plain("m")],
            &one(p.clone()),
            &Assets::default(),
        );
        p.size = [1e30, 1e30];
        let _ = drawn(&[TestMaterial::plain("m")], &one(p), &Assets::default());
    }

    #[test]
    fn approximations_say_what_was_not_drawn_as_the_game_would() {
        let mut m = TestMaterial::with_image("m", 0);
        m.maps.push((1, 0, 0));
        let mut r = root();
        r.children.push(TestPane::new(
            "t",
            TestKind::Text {
                material: 0,
                font: 0,
                string: vec![],
                size: [7.0, 7.0],
            },
            [1.0, 1.0],
        ));
        let mut turned = TestPane::picture("x", [1.0, 1.0]);
        turned.rotate = [10.0, 0.0, 0.0];
        r.children.push(turned);
        let bytes = layout_bytes(
            [20.0, 20.0],
            &["a.bclim", "b.bclim"],
            &["f.bcfnt"],
            &[m],
            &r,
        );
        let lines = layout::read(&bytes)
            .unwrap()
            .approximations(&Assets::default());
        assert_eq!(lines.len(), 3, "{lines:?}");
    }

    #[test]
    fn drawing_stops_at_its_budget_and_says_so() {
        let mut r = root();
        r.children.push(TestPane::picture("a", [20.0, 20.0]));
        r.children.push(TestPane::picture("b", [20.0, 20.0]));
        let bytes = layout_bytes([20.0, 20.0], &[], &[], &[TestMaterial::plain("m")], &r);
        let l = layout::read(&bytes).unwrap();
        let d = draw_within(&l, &Assets::default(), 500);
        assert_eq!(d.pane_at(10, 10), Some(1), "the first got through");
        assert!(d.cut_short);
        assert!(!draw(&l, &Assets::default()).cut_short);
    }

    #[test]
    fn image_at_picks_topmost_and_handles_rotation() {
        let materials = [
            TestMaterial::with_image("ma", 0),
            TestMaterial::with_image("mb", 1),
            TestMaterial::plain("plain"),
        ];
        let picture = |name, material: u16, size| {
            TestPane::new(
                name,
                TestKind::Picture {
                    material,
                    colors: [[255; 4]; 4],
                },
                size,
            )
        };
        let mut r = root();
        r.children.push(picture("under", 0, [20.0, 20.0]));
        // a thin bar turned upright: 2 wide, 12 tall on the canvas
        let mut bar = picture("bar", 1, [12.0, 2.0]);
        bar.rotate = [0.0, 0.0, 90.0];
        r.children.push(bar);
        let mut hidden = picture("hidden", 1, [20.0, 20.0]);
        hidden.translate = [-8.0, 8.0, 0.0];
        hidden.size = [4.0, 4.0];
        hidden.flags = 0;
        r.children.push(hidden);
        let mut blank = picture("blank", 2, [4.0, 4.0]);
        blank.translate = [8.0, -8.0, 0.0];
        r.children.push(blank);
        let bytes = layout_bytes([20.0, 20.0], &["a.bclim", "b.bclim"], &[], &materials, &r);
        let l = layout::read(&bytes).unwrap();
        let d = draw(&l, &Assets::default());
        assert_eq!(
            d.image_at(&l, 10, 5).as_deref(),
            Some("b.bclim"),
            "on the bar"
        );
        assert_eq!(
            d.image_at(&l, 5, 10).as_deref(),
            Some("a.bclim"),
            "beside the bar"
        );
        assert_eq!(
            d.image_at(&l, 1, 1).as_deref(),
            Some("a.bclim"),
            "hidden is skipped"
        );
        assert_eq!(d.image_at(&l, 18, 18), None, "a picture without an image");
        assert_eq!(d.image_at(&l, 20, 3), None, "outside");
        assert_eq!(d.image_at(&l, usize::MAX, usize::MAX), None);
        let empty = Layout {
            panes: Vec::new(),
            ..l.clone()
        };
        assert_eq!(d.image_at(&empty, 10, 10), None);
    }

    #[test]
    fn image_at_skips_clear_pictures_and_other_panes() {
        let materials = [
            TestMaterial::with_image("ma", 0),
            TestMaterial::with_image("mb", 1),
        ];
        let mut r = root();
        r.children.push(TestPane::picture("under", [20.0, 20.0]));
        let mut clear = TestPane::new(
            "clear",
            TestKind::Picture {
                material: 1,
                colors: [[255; 4]; 4],
            },
            [20.0, 20.0],
        );
        clear.alpha = 0;
        r.children.push(clear);
        // a clear parent makes its child clear when the child takes its alpha
        let mut parent = TestPane::new("n", TestKind::Null, [1.0, 1.0]);
        parent.alpha = 0;
        let mut child = TestPane::new(
            "child",
            TestKind::Picture {
                material: 1,
                colors: [[255; 4]; 4],
            },
            [20.0, 20.0],
        );
        child.flags = 3;
        parent.children.push(child);
        r.children.push(parent);
        r.children.push(TestPane::new(
            "window",
            TestKind::Window {
                material: 1,
                frames: Vec::new(),
            },
            [20.0, 20.0],
        ));
        r.children.push(TestPane::new(
            "text",
            TestKind::Text {
                material: 1,
                font: 0,
                string: vec![u16::from(b'A')],
                size: [4.0, 4.0],
            },
            [20.0, 20.0],
        ));
        let bytes = layout_bytes(
            [20.0, 20.0],
            &["a.bclim", "b.bclim"],
            &["f.bcfnt"],
            &materials,
            &r,
        );
        let l = layout::read(&bytes).unwrap();
        let d = draw(&l, &Assets::default());
        assert_eq!(d.image_at(&l, 10, 10).as_deref(), Some("a.bclim"));
    }

    #[test]
    fn tables_list_panes_and_materials() {
        let mut m = TestMaterial::with_image("ma", 1);
        m.colors[0] = [1, 2, 3, 4];
        m.blend = Some([1, 2, 3, 0]);
        m.stages.push([0; 12]);
        let mut r = root();
        let mut p = TestPane::picture("pic", [4.0, 6.0]);
        p.translate = [1.0, 2.0, 0.0];
        p.alpha = 128;
        p.children
            .push(TestPane::new("inner", TestKind::Bounding, [1.0, 1.0]));
        r.children.push(p);
        let bytes = layout_bytes(
            [20.0, 20.0],
            &["a.bclim", "b.bclim"],
            &[],
            &[m, TestMaterial::plain("unused")],
            &r,
        );
        let l = layout::read(&bytes).unwrap();
        let (panes, materials) = tables(&l);
        assert_eq!(panes.len(), 3);
        assert_eq!(panes[0].name, "root");
        assert_eq!(panes[0].parent, None);
        assert_eq!(panes[0].depth, 0);
        let pic = &panes[1];
        assert_eq!((pic.kind, pic.parent.as_deref()), ("picture", Some("root")));
        assert_eq!(
            (pic.depth, pic.position, pic.size),
            (1, [1.0, 2.0, 0.0], [4.0, 6.0])
        );
        assert_eq!((pic.alpha, pic.visible), (128, true));
        assert_eq!(pic.material.as_deref(), Some("ma"));
        let inner = &panes[2];
        assert_eq!(
            (inner.kind, inner.depth, inner.material.as_deref()),
            ("bounding", 2, None)
        );
        assert_eq!(inner.parent.as_deref(), Some("pic"));

        assert_eq!(materials.len(), 2);
        let ma = &materials[0];
        assert_eq!(ma.name, "ma");
        assert_eq!(ma.textures, ["b.bclim"]);
        assert_eq!(ma.colors[0], [1, 2, 3, 4]);
        assert_eq!(ma.stages, 1);
        assert_eq!(ma.blend.map(|b| b.op), Some(1));
        assert_eq!(ma.panes, 1);
        assert_eq!((materials[1].panes, materials[1].stages), (0, 0));
        assert!(materials[1].textures.is_empty());

        let (p, m) = tables(&Layout {
            width: 0.0,
            height: 0.0,
            images: Vec::new(),
            fonts: Vec::new(),
            materials: Vec::new(),
            panes: Vec::new(),
        });
        assert!(p.is_empty() && m.is_empty());
    }
}
