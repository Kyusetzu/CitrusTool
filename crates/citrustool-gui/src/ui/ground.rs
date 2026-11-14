//! The citrus ground behind the dark theme and the glass frames of the panels.

use eframe::egui::{
    self, Color32, Context, Frame, Id, LayerId, Margin, Painter, Pos2, Rect, Shadow, Stroke,
    TextureHandle, TextureOptions, Ui, pos2, vec2,
};

use crate::look::{self, Look};

/// Logical size of one ground or grain tile in points.
const TILE: f32 = 512.0;
/// The fixed seed of the ground tile, so the ground looks the same on every start.
const GROUND_SEED: u32 = 0x00C1_7205;
/// The fixed seed of the grain tile.
const GRAIN_SEED: u32 = 0x0009_AA17;

/// Which kind of glass a frame is.
#[derive(Clone, Copy)]
#[allow(dead_code)] // used by the panels from Task 3 on
pub(super) enum Glass {
    Panel,
    Bar,
    Window,
}

/// The frame of a glass surface: fill, edge, radius, shadow and the margin of today's frame there.
#[allow(dead_code)] // used by the panels from Task 3 on
pub(super) fn glass(kind: Glass) -> Frame {
    let (radius, (x, y, blur, alpha), margin) = match kind {
        Glass::Panel => (Look::PANEL_RADIUS, Look::PANEL_SHADOW, Margin::same(8)),
        Glass::Bar => (
            Look::BAR_RADIUS,
            Look::PANEL_SHADOW,
            Margin::symmetric(16, 10),
        ),
        Glass::Window => (Look::PANEL_RADIUS, Look::WINDOW_SHADOW, Margin::same(16)),
    };
    Frame::new()
        .fill(Look::GLASS)
        .stroke(Stroke::new(1.0, Look::EDGE))
        .corner_radius(radius)
        .shadow(Shadow {
            offset: [x as i8, y as i8],
            blur: blur as u8,
            spread: 0,
            color: Color32::from_black_alpha((alpha * 255.0).round() as u8),
        })
        .inner_margin(margin)
}

fn tile_key(ctx: &Context, name: &str) -> Id {
    #[allow(deprecated)] // a salted id from a name and the density is what is wanted here
    Id::new((name, ctx.pixels_per_point().to_bits()))
}

fn cached_tile(ctx: &Context, name: &str) -> Option<TextureHandle> {
    let id = tile_key(ctx, name);
    ctx.data(|d| d.get_temp::<TextureHandle>(id))
}

/// The ground texture if it was already made for the current density (it never creates one).
#[cfg(test)]
pub(super) fn cached_ground(ctx: &Context) -> Option<TextureHandle> {
    cached_tile(ctx, "citrus-ground")
}

/// A tile texture for the current pixel density, created once per density and cached in `ctx`.
fn tile_texture(
    ctx: &Context,
    name: &str,
    make: fn(usize, u32) -> egui::ColorImage,
    seed: u32,
) -> TextureHandle {
    if let Some(handle) = cached_tile(ctx, name) {
        return handle;
    }
    let ppp = ctx.pixels_per_point();
    let id = tile_key(ctx, name);
    let px = (TILE * ppp).round().max(1.0) as usize;
    let handle = ctx.load_texture(
        format!("{name}@{ppp}"),
        make(px, seed),
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    handle
}

/// The ground texture for the current pixel density.
pub(super) fn ground_texture(ctx: &Context) -> TextureHandle {
    tile_texture(ctx, "citrus-ground", look::ground_tile, GROUND_SEED)
}

/// Draws `tile` repeatedly over `rect`, in 512-point steps from its top-left corner.
fn tile_over(painter: &Painter, tile: &TextureHandle, rect: Rect, tint: Color32) {
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let mut y = rect.top();
    while y < rect.bottom() {
        let mut x = rect.left();
        while x < rect.right() {
            let cell = Rect::from_min_size(pos2(x, y), vec2(TILE, TILE));
            painter.image(tile.id(), cell, uv, tint);
            x += TILE;
        }
        y += TILE;
    }
}

/// Paints the ground tile over the screen and the five segment walls on the background layer.
pub(super) fn paint_ground(ctx: &Context) {
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(LayerId::background());
    tile_over(&painter, &ground_texture(ctx), screen, Color32::WHITE);
    // Five walls fan out from the lower left corner, 3 px wide at 5 % white.
    let wall = Stroke::new(3.0, Color32::from_white_alpha(13));
    let origin = Pos2::new(screen.left(), screen.bottom());
    let (w, h) = (screen.width(), screen.height());
    for t in [0.15, 0.35, 0.55, 0.75, 0.95] {
        let end = pos2(screen.left() + w * t, screen.top());
        let side = pos2(screen.right(), screen.bottom() - h * t);
        painter.line_segment([origin, end], wall);
        painter.line_segment([origin, side], wall);
    }
}

/// Lays the grain tile over `rect` at 5 %, clipped to it. Panels and bars call this.
#[allow(dead_code)] // used by the panels from Task 3 on
pub(super) fn grain(ui: &Ui, rect: Rect) {
    let tile = tile_texture(ui.ctx(), "citrus-grain", look::grain_tile, GRAIN_SEED);
    let painter = ui.painter().with_clip_rect(rect);
    tile_over(&painter, &tile, rect, Color32::WHITE);
}
