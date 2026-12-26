//! A collision file seen from above: the ground of a course as a map, and how high it lies.

use crate::kcl::Collision;
use crate::render::Image;

/// The most pixels [`Ground::draw`] makes, and the most it looks at for them: more triangles than
/// any course has could each cover the whole map.
const MAX_PIXELS: usize = 16 << 20;
const MAX_WORK: usize = 1 << 30;

/// How far below its ground something may lie at most, and how many times as far as a floor below
/// it one overhead counts. Points of courses lie up to about 30 under their road, with the next
/// floor far below; under a bridge the two are about as near.
const SUNK: f32 = 30.0;
const OVERHEAD: f32 = 5.0;

/// What a triangle is on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Something drives on it.
    Floor,
    /// It stands upright: a line.
    Wall,
    /// Bounds and triggers, which the player does not see.
    Unseen,
}

#[derive(Debug, Clone, Copy)]
struct Face {
    /// x, y, z of each corner.
    corners: [[f32; 3]; 3],
    part: Part,
    /// How much it faces up, 0 to 1.
    up: f32,
    kind: u8,
}

/// The part of a course the map shows: x to the right, z down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// x and z of the upper left corner.
    pub from: [f32; 2],
    /// How long a pixel is on the course.
    pub pixel: f32,
    pub width: usize,
    pub height: usize,
}

impl Window {
    /// A window of `width` by `height` pixels that shows all between two corners, with a little
    /// room around it.
    pub fn around(low: [f32; 2], high: [f32; 2], width: usize, height: usize) -> Window {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let wide = [0, 1].map(|i| (high[i] - low[i]).max(1.0));
        let pixel = (wide[0] / w).max(wide[1] / h) * 1.06;
        let from = [
            (low[0] + high[0] - pixel * w) / 2.0,
            (low[1] + high[1] - pixel * h) / 2.0,
        ];
        Window {
            from,
            pixel,
            width,
            height,
        }
    }
}

/// The ground of a course.
#[derive(Debug, Clone)]
pub struct Ground {
    faces: Vec<Face>,
}

impl Ground {
    /// The kinds of Mario Kart 7 (the low five bits of the number) say what is ground and what a
    /// wall; elsewhere where a triangle faces does.
    pub fn new(c: &Collision) -> Ground {
        let faces = c.prisms.iter().filter_map(|p| {
            let corners = c.corners(p)?;
            let up = c.normals.get(usize::from(p.face))?[1];
            let kind = (p.attribute & 0x1F) as u8;
            let part = match kind {
                0x17.. if c.radius.is_some() => Part::Unseen,
                0x10..=0x16 if c.radius.is_some() => Part::Wall,
                _ if up > 0.05 => Part::Floor,
                _ if up > -0.05 => Part::Wall,
                // the underside of a bridge would hide what lies on it
                _ => return None,
            };
            let kind = if c.radius.is_some() { kind } else { 0 };
            Some(Face {
                corners,
                part,
                up: up.clamp(0.0, 1.0),
                kind,
            })
        });
        Ground {
            faces: faces.collect(),
        }
    }

    /// No ground at all.
    pub fn empty() -> Ground {
        Ground { faces: Vec::new() }
    }

    /// The corners of what is seen, x and z.
    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        let seen = self.faces.iter().filter(|f| f.part != Part::Unseen);
        seen.flat_map(|f| f.corners).fold(None, |all, [x, _, z]| {
            let (low, high) = all.unwrap_or(([x, z], [x, z]));
            Some((
                [low[0].min(x), low[1].min(z)],
                [high[0].max(x), high[1].max(z)],
            ))
        })
    }

    /// How high each floor lies at x and z.
    fn floors(&self, x: f32, z: f32) -> impl Iterator<Item = f32> + '_ {
        let floors = self.faces.iter().filter(|f| f.part == Part::Floor);
        floors.filter_map(move |f| {
            let weights = weights(&f.corners, x, z)?;
            let inside = weights.iter().all(|&w| w >= -1e-4);
            inside.then(|| (0..3).map(|i| weights[i] * f.corners[i][1]).sum::<f32>())
        })
    }

    /// How high the ground lies at x and z; of several floors above each other, the nearest to
    /// `near`.
    pub fn height(&self, x: f32, z: f32, near: f32) -> Option<f32> {
        let far = |v: &f32| (v - near).abs();
        self.floors(x, z).min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    /// How high the ground lies that something at x, z and `y` belongs to: the floor below it, or
    /// one it has sunk into a little; what is overhead is none, unless there is nothing else.
    pub fn under(&self, x: f32, z: f32, y: f32) -> Option<f32> {
        let far = |v: &f32| if *v > y { (v - y) * OVERHEAD } else { y - v };
        self.floors(x, z)
            .filter(|v| *v <= y + SUNK)
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .or_else(|| self.height(x, z, y))
    }

    /// The map of a window, see-through where there is nothing; light or dark, as what it lies on.
    pub fn draw(&self, window: Window, dark: bool) -> Image {
        let (width, height) = (window.width, window.height);
        let mut image = Image {
            width,
            height,
            pixels: Vec::new(),
        };
        let sound = window.pixel.is_finite() && window.pixel > 0.0;
        let pixels = width.saturating_mul(height);
        if pixels > MAX_PIXELS || !sound {
            image.width = 0;
            image.height = 0;
            return image;
        }
        image.pixels = vec![[0; 4]; pixels];
        let mut tops = vec![f32::NEG_INFINITY; pixels];
        let (low, high) = self.levels();
        let mut work = 0;
        for part in [Part::Unseen, Part::Floor] {
            for f in self.faces.iter().filter(|f| f.part == part) {
                // what is not seen lies under all that is
                if part == Part::Unseen && f.up < 0.05 {
                    continue;
                }
                let Some((xs, ys)) = window.covered(&f.corners) else {
                    continue;
                };
                work += xs.len() * ys.len();
                if work > MAX_WORK {
                    break;
                }
                for y in ys {
                    let z = window.from[1] + (y as f32 + 0.5) * window.pixel;
                    for x in xs.clone() {
                        let at = window.from[0] + (x as f32 + 0.5) * window.pixel;
                        let Some(w) = weights(&f.corners, at, z) else {
                            break;
                        };
                        if w.iter().any(|&w| w < 0.0) {
                            continue;
                        }
                        let i = y * width + x;
                        if part == Part::Unseen {
                            image.pixels[i] = if dark {
                                [255, 255, 255, 14]
                            } else {
                                [0, 0, 0, 12]
                            };
                            continue;
                        }
                        let top = (0..3).map(|k| w[k] * f.corners[k][1]).sum::<f32>();
                        if top > tops[i] {
                            tops[i] = top;
                            let level = ((top - low) / (high - low).max(1.0)).clamp(0.0, 1.0);
                            image.pixels[i] = color(f.kind, f.up, level, dark);
                        }
                    }
                }
            }
        }
        for f in self.faces.iter().filter(|f| f.part == Part::Wall) {
            work += width + height;
            if work > MAX_WORK {
                break;
            }
            let ink = if dark {
                [215, 220, 225, 70]
            } else {
                [40, 44, 50, 70]
            };
            for i in 0..3 {
                let (a, b) = (f.corners[i], f.corners[(i + 1) % 3]);
                window.line(&mut image, [a[0], a[2]], [b[0], b[2]], ink);
            }
        }
        image
    }

    /// The heights between which most of the ground lies.
    fn levels(&self) -> (f32, f32) {
        let floors = self.faces.iter().filter(|f| f.part == Part::Floor);
        let mut all: Vec<f32> = floors.map(|f| f.corners[0][1]).collect();
        all.sort_by(f32::total_cmp);
        let at = |part: f32| {
            let i = (all.len().saturating_sub(1)) as f32 * part;
            all.get(i as usize).copied().unwrap_or(0.0)
        };
        (at(0.05), at(0.95))
    }
}

/// How much each corner counts at x and z, 1 in all; None for a triangle seen from its edge.
fn weights(c: &[[f32; 3]; 3], x: f32, z: f32) -> Option<[f32; 3]> {
    let side = |a: [f32; 3], b: [f32; 3]| {
        let (ax, az) = (f64::from(a[0]), f64::from(a[2]));
        let (bx, bz) = (f64::from(b[0]), f64::from(b[2]));
        (bx - ax) * (f64::from(z) - az) - (bz - az) * (f64::from(x) - ax)
    };
    let [a, b, d] = [side(c[1], c[2]), side(c[2], c[0]), side(c[0], c[1])];
    let all = a + b + d;
    (all.abs() > 1e-6).then(|| [a, b, d].map(|v| (v / all) as f32))
}

/// Ground of the kind 0 is grey, the others have a hue each; higher is lighter, steep darker.
fn color(kind: u8, up: f32, level: f32, dark: bool) -> [u8; 4] {
    // those that lie next to each other on most courses have hues that look like land
    let hue = match kind {
        2 => 0.2,
        3 => 0.36,
        5 => 0.11,
        _ => (f32::from(kind) * 0.618_034 + 0.02).fract(),
    } * 6.0;
    let strong = if kind == 0 { 0.0 } else { 0.2 };
    let light = if dark {
        0.24 + 0.2 * level
    } else {
        0.68 + 0.18 * level
    };
    let light = light * (0.72 + 0.28 * up);
    let part = |shift: f32| {
        let away = (((hue + shift) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
        let v = light * (1.0 - strong + 2.0 * strong * away * if dark { 1.0 } else { 0.5 });
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    [part(0.0), part(4.0), part(2.0), 255]
}

impl Window {
    /// The pixels a triangle may cover.
    fn covered(
        &self,
        corners: &[[f32; 3]; 3],
    ) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        let range = |axis: usize, from: f32, most: usize| {
            let all = corners.map(|c| (c[axis] - from) / self.pixel);
            let low = all.iter().copied().fold(f32::INFINITY, f32::min);
            let high = all.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let first = low.floor().max(0.0) as usize;
            let last = (high.ceil().max(0.0) as usize).min(most);
            (first < last).then_some(first..last)
        };
        Some((
            range(0, self.from[0], self.width)?,
            range(2, self.from[1], self.height)?,
        ))
    }

    /// Draws a disc of `radius` pixels around a place of the course.
    pub fn dot(&self, image: &mut Image, at: [f32; 2], radius: i32, ink: [u8; 4]) {
        let [x, y] = [0, 1].map(|i| ((at[i] - self.from[i]) / self.pixel).floor());
        // far out nothing shows, and the numbers below stay small
        if !(x.abs() < 1e6 && y.abs() < 1e6) {
            return;
        }
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                if dx * dx + dy * dy <= radius * radius
                    && (0..self.width as i32).contains(&px)
                    && (0..self.height as i32).contains(&py)
                {
                    image.pixels[py as usize * self.width + px as usize] = ink;
                }
            }
        }
    }

    /// Draws a line between two places of the course.
    pub fn line(&self, image: &mut Image, a: [f32; 2], b: [f32; 2], ink: [u8; 4]) {
        let at = |p: [f32; 2]| [0, 1].map(|i| f64::from((p[i] - self.from[i]) / self.pixel));
        let (a, b) = (at(a), at(b));
        if a.iter().chain(&b).any(|v| !v.is_finite()) {
            return;
        }
        let to = [self.width as f64, self.height as f64];
        // the part inside the window
        let (mut first, mut last) = (0.0f64, 1.0f64);
        for i in 0..2 {
            let way = b[i] - a[i];
            if way == 0.0 {
                if !(0.0..to[i]).contains(&a[i]) {
                    return;
                }
                continue;
            }
            let (p, q) = (-a[i] / way, (to[i] - a[i]) / way);
            first = first.max(p.min(q));
            last = last.min(p.max(q));
        }
        if first > last {
            return;
        }
        let long = (last - first) * (b[0] - a[0]).abs().max((b[1] - a[1]).abs());
        let steps = long.ceil().max(1.0) as usize;
        for n in 0..=steps {
            let t = first + (last - first) * n as f64 / steps as f64;
            let [x, y] = [0, 1].map(|i| (a[i] + (b[i] - a[i]) * t).floor());
            if x >= 0.0 && y >= 0.0 && x < to[0] && y < to[1] {
                blend(&mut image.pixels[y as usize * self.width + x as usize], ink);
            }
        }
    }
}

/// Lays a colour over a pixel, as much as its last part says.
fn blend(pixel: &mut [u8; 4], ink: [u8; 4]) {
    let over = u32::from(ink[3]);
    let under = u32::from(pixel[3]) * (255 - over) / 255;
    let all = over + under;
    if all == 0 {
        return;
    }
    for i in 0..3 {
        let c = (u32::from(ink[i]) * over + u32::from(pixel[i]) * under) / all;
        pixel[i] = c as u8;
    }
    pixel[3] = all as u8;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kcl;
    use crate::testing::kcl_bytes;

    fn ground() -> Ground {
        Ground::new(&kcl::read(&kcl_bytes(true)).unwrap())
    }

    #[test]
    fn the_ground_is_drawn_from_above_with_its_walls() {
        let g = ground();
        assert_eq!(g.bounds(), Some(([0.0, 0.0], [30.0, 40.0])));
        // a pixel for each unit
        let w = Window {
            from: [-5.0, -5.0],
            pixel: 1.0,
            width: 50,
            height: 60,
        };
        for dark in [true, false] {
            let image = g.draw(w, dark);
            let at = |x: f32, z: f32| image.pixels[(z + 5.0) as usize * 50 + (x + 5.0) as usize];
            // the triangle's inside, what lies past its long side, and around it
            assert_eq!(at(5.0, 5.0)[3], 255);
            assert_eq!(at(28.0, 38.0), [0; 4]);
            assert_eq!(at(-3.0, 5.0), [0; 4]);
            // the wall along x = 0
            assert_ne!(at(0.0, 20.0), at(5.0, 5.0));
            assert_eq!(at(0.0, 20.0)[3], 255);
        }
        let all = Window::around([0.0, 0.0], [30.0, 40.0], 100, 100);
        assert!(all.pixel > 0.4 && all.pixel < 0.45);
        assert!((all.from[0] + 50.0 * all.pixel - 15.0).abs() < 1e-3);
    }

    #[test]
    fn the_height_is_that_of_the_nearest_floor() {
        let mut g = ground();
        assert_eq!(g.height(5.0, 5.0, 100.0), Some(0.0));
        assert_eq!(g.height(29.0, 39.0, 0.0), None);
        // a sloping bridge over it
        let corners = [[0.0, 10.0, 0.0], [0.0, 50.0, 40.0], [30.0, 10.0, 0.0]];
        g.faces.push(Face {
            corners,
            ..g.faces[0]
        });
        assert_eq!(g.height(5.0, 5.0, 2.0), Some(0.0));
        let high = g.height(5.0, 5.0, 14.0).unwrap();
        assert!((high - 15.0).abs() < 1e-3, "{high}");
        // under the bridge the ground is the one below, however near the bridge is
        assert_eq!(g.under(5.0, 5.0, 10.0), Some(0.0));
        assert_eq!(g.under(5.0, 35.0, 1.0), g.height(5.0, 35.0, 1.0));
        let on = |y: f32| (g.under(5.0, 5.0, y).unwrap() - 15.0).abs() < 1e-3;
        // on it, over it, and sunk in a little
        assert!(on(15.0) && on(400.0) && on(14.0));
        // below everything the nearest is all there is
        assert_eq!(g.under(5.0, 5.0, -500.0), Some(0.0));
    }

    #[test]
    fn a_window_that_cannot_be_drawn_is_empty() {
        let g = ground();
        let w = Window {
            from: [0.0, 0.0],
            pixel: 1.0,
            width: 10,
            height: 10,
        };
        for bad in [
            Window { pixel: 0.0, ..w },
            Window {
                pixel: f32::NAN,
                ..w
            },
            Window {
                width: usize::MAX,
                ..w
            },
        ] {
            assert!(g.draw(bad, true).pixels.is_empty());
        }
        // far away, far too near, and lost
        for (from, pixel) in [
            ([1e30, -1e30], 1.0),
            ([0.0, 0.0], 1e-30),
            ([0.0, 0.0], 1e-38),
            ([f32::NAN, 0.0], 1.0),
        ] {
            assert_eq!(g.draw(Window { from, pixel, ..w }, false).pixels.len(), 100);
        }
        assert!(Ground::empty().bounds().is_none());
    }
}
