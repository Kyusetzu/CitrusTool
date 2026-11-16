//! The citrus ground behind both themes and the glass frames of the panels.

use eframe::egui::{
    self, Color32, Context, Frame, Id, LayerId, Margin, Painter, Pos2, Rect, Stroke, TextureHandle,
    TextureOptions, Theme, Ui, pos2, vec2,
};

use crate::look::{self, Look};

/// Logical size of one ground or grain tile in points.
const TILE: f32 = 512.0;
/// The fixed seed of the grain tile.
const GRAIN_SEED: u32 = 0x0009_AA17;

/// Which kind of glass a frame is.
#[derive(Clone, Copy)]
pub(super) enum Glass {
    Panel,
    Bar,
    Window,
}

/// The frame of a glass surface in `theme`: fill, edge, radius, shadow and the margin of today's
/// frame there.
pub(super) fn glass(kind: Glass, theme: Theme) -> Frame {
    let t = Look::of(theme);
    let (radius, shadow, margin) = match kind {
        Glass::Panel => (Look::PANEL_RADIUS, t.panel_shadow, Margin::same(8)),
        Glass::Bar => (Look::BAR_RADIUS, t.panel_shadow, Margin::symmetric(16, 10)),
        Glass::Window => (Look::PANEL_RADIUS, t.window_shadow, Margin::same(16)),
    };
    // light windows take the denser window glass; dark keeps the panel glass
    let fill = match (kind, theme) {
        (Glass::Window, Theme::Light) => t.window_glass,
        _ => t.glass,
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, t.edge))
        .corner_radius(radius)
        .shadow(crate::theme::shadow(shadow))
        .inner_margin(margin)
}

/// The cache slot of a tile texture: one per name and theme, holding the density it was made
/// for, so switching the theme shows the other theme's tile at once.
fn slot(name: &str, theme: Theme) -> Id {
    Id::unique(("citrus-tile", name, theme))
}

fn cached_tile(ctx: &Context, name: &str) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point().to_bits();
    ctx.data(|d| d.get_temp::<(u32, TextureHandle)>(slot(name, ctx.theme())))
        .and_then(|(made_for, handle)| (made_for == ppp).then_some(handle))
}

/// The ground texture if it was already made for the current density and theme (it never
/// creates one).
#[cfg(test)]
pub(super) fn cached_ground(ctx: &Context) -> Option<TextureHandle> {
    cached_tile(ctx, "citrus-ground")
}

/// A cached tile by name, for tests.
#[cfg(test)]
pub(super) fn cached_tile_for_test(ctx: &Context, name: &str) -> Option<TextureHandle> {
    cached_tile(ctx, name)
}

/// Physical pixels of one tile at the current density.
fn tile_px(ctx: &Context) -> usize {
    (TILE * ctx.pixels_per_point()).round().max(1.0) as usize
}

/// Logical size of one tile: its pixels divided by the density, so it is never rescaled.
pub(super) fn tile_points(ctx: &Context) -> f32 {
    tile_px(ctx) as f32 / ctx.pixels_per_point()
}

/// A tile texture for the current pixel density and theme, made once per density and theme and
/// cached in `ctx`. Each theme keeps its own; switching the density replaces (and so frees) the
/// current theme's texture of the previous one and drops the other theme's, which no longer fits.
fn tile_texture(
    ctx: &Context,
    name: &str,
    make: fn(usize, u32, Theme) -> egui::ColorImage,
    seed: u32,
) -> TextureHandle {
    if let Some(handle) = cached_tile(ctx, name) {
        return handle;
    }
    let (ppp, theme) = (ctx.pixels_per_point(), ctx.theme());
    let handle = ctx.load_texture(
        format!("{name}-{theme:?}@{ppp}"),
        make(tile_px(ctx), seed, theme),
        TextureOptions::LINEAR,
    );
    let other = match theme {
        Theme::Dark => Theme::Light,
        Theme::Light => Theme::Dark,
    };
    ctx.data_mut(|d| {
        if d.get_temp::<(u32, TextureHandle)>(slot(name, other))
            .is_some_and(|(made_for, _)| made_for != ppp.to_bits())
        {
            d.remove::<(u32, TextureHandle)>(slot(name, other));
        }
        d.insert_temp(slot(name, theme), (ppp.to_bits(), handle.clone()));
    });
    handle
}

/// The ground texture for the current pixel density and theme.
pub(super) fn ground_texture(ctx: &Context) -> TextureHandle {
    tile_texture(ctx, "citrus-ground", look::ground_tile, look::GROUND_SEED)
}

/// The segment walls: 3 px, white at 5 % in dark, black at 4 % in light.
pub(super) fn wall_stroke(theme: Theme) -> Stroke {
    Stroke::new(3.0, look::wall(theme))
}

/// Draws `tile` over `rect` on a grid of `size`-point cells that starts at `origin`, so the tiles
/// land on the same whole physical pixels wherever `rect` lies.
fn tile_over(
    painter: &Painter,
    tile: &TextureHandle,
    size: f32,
    origin: Pos2,
    rect: Rect,
    tint: Color32,
) {
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let first = |from: f32, o: f32| o + ((from - o) / size).floor() * size;
    let mut y = first(rect.top(), origin.y);
    while y < rect.bottom() {
        let mut x = first(rect.left(), origin.x);
        while x < rect.right() {
            let cell = Rect::from_min_size(pos2(x, y), vec2(size, size));
            painter.image(tile.id(), cell, uv, tint);
            x += size;
        }
        y += size;
    }
}

/// The five segment walls of the mockup (a 1440 x 900 window), scaled to `screen`.
fn walls(screen: Rect) -> [[Pos2; 2]; 5] {
    const FROM: (f32, f32) = (-180.0, 1240.0);
    const TO: [(f32, f32); 5] = [
        (420.0, -40.0),
        (900.0, -40.0),
        (1460.0, 160.0),
        (1460.0, 640.0),
        (1460.0, 1040.0),
    ];
    let at = |(x, y): (f32, f32)| {
        pos2(
            screen.min.x + x * screen.width() / 1440.0,
            screen.min.y + y * screen.height() / 900.0,
        )
    };
    TO.map(|to| [at(FROM), at(to)])
}

/// Paints the ground tile over the screen and the five segment walls on the background layer.
pub(super) fn paint_ground(ctx: &Context) {
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(LayerId::background());
    let tile = ground_texture(ctx);
    tile_over(
        &painter,
        &tile,
        tile_points(ctx),
        screen.min,
        screen,
        Color32::WHITE,
    );
    let wall = wall_stroke(ctx.theme());
    for points in walls(screen) {
        painter.line_segment(points, wall);
    }
}

/// The white inset line along the top of a light glass frame `rect` with corner `radius`: 1 px,
/// one below the edge, between the corners. Dark glass has none.
pub(super) fn top_line(painter: &Painter, rect: Rect, radius: f32, theme: Theme) {
    if theme == Theme::Light {
        let line = Rect::from_min_max(
            pos2(rect.min.x + radius, rect.min.y + 1.0),
            pos2(rect.max.x - radius, rect.min.y + 2.0),
        );
        painter.rect_filled(line, 0.0, Look::LIGHT.top_line);
    }
}

/// Lays the grain tile over `rect` (5 % in dark, 4 % in light), clipped to it, on the screen's
/// tile grid. Panels and bars call this.
pub(super) fn grain(ui: &Ui, rect: Rect) {
    let tile = tile_texture(ui.ctx(), "citrus-grain", look::grain_tile, GRAIN_SEED);
    let painter = ui.painter().with_clip_rect(rect);
    let origin = ui.ctx().content_rect().min;
    tile_over(
        &painter,
        &tile,
        tile_points(ui.ctx()),
        origin,
        rect,
        Color32::WHITE,
    );
}
