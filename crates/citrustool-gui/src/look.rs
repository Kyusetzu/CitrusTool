//! The Material You look as tokens: the colour roles of the chosen seed and theme, with the
//! Material 3 shapes, sizes and type scale every widget takes. [`crate::theme`] builds egui's
//! style from them and [`crate::widgets`] draws the components with them.

use std::sync::Mutex;

use eframe::egui::{Color32, Context, FontFamily, FontId, Id, Theme, Ui};

use crate::scheme::{self, Roles};

/// The seed of a context no seed was applied to: Lime, the first in the settings.
pub const DEFAULT_SEED: Color32 = scheme::SEEDS[0].1;

/// The Material 3 state layers: the content colour over a control at 8 % while hovered and 12 %
/// while pressed.
pub const HOVER: f32 = 0.08;
pub const PRESSED: f32 = 0.12;
/// A disabled control: its content at 38 %, its container at 12 % (of on-surface).
pub const DISABLED_CONTENT: f32 = 0.38;
pub const DISABLED_CONTAINER: f32 = 0.12;

/// Corner radii in points; 255 rounds fully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Radius {
    /// Panes.
    pub pane: u8,
    /// Cards inside a pane.
    pub card: u8,
    /// The large action of a step.
    pub large_action: u8,
    /// The large play button, and the bar a player floats in.
    pub play: u8,
    /// Chips, the kind tag and small marks.
    pub chip: u8,
    /// Dialogs and sheets.
    pub dialog: u8,
    /// Menus and popups.
    pub menu: u8,
    /// Buttons, the search pill, list rows, segmented ends.
    pub full: u8,
}

/// Sizes and gaps in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    /// Between panes and from the window's edge.
    pub gap: f32,
    /// Buttons, icon buttons and segmented buttons.
    pub button: f32,
    /// The large action of a step.
    pub large_action: f32,
    /// The large play button of a player.
    pub play: f32,
    pub chip: f32,
    pub search: f32,
    /// A two-line list row (headline and supporting text), as the mockup's library rows.
    pub list_row: f32,
    /// A one-line list row: 40, not M3's 56, as the mockup's explorer tree and animation rows,
    /// so long lists stay dense.
    pub list_row_one_line: f32,
    /// A row of the explorer's tree: denser than a list row, for the long trees of a game.
    pub tree_row: f32,
    /// A tab of a tab row.
    pub tab: f32,
    /// The switch's track; its handle is 16 off and 24 on.
    pub switch: [f32; 2],
    /// The slider's track height and its handle.
    pub slider_track: f32,
    pub slider_handle: [f32; 2],
    /// A symbol inside a button or chip, and on its own (icon buttons).
    pub icon_small: f32,
    pub icon: f32,
    /// The keyboard focus ring: its width and its gap outside the control.
    pub focus_ring: f32,
    pub focus_gap: f32,
}

/// A weight of Roboto Flex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
}

/// One role of the type scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeRole {
    pub size: f32,
    pub weight: Weight,
}

impl TypeRole {
    const fn new(size: f32, weight: Weight) -> Self {
        Self { size, weight }
    }

    /// The font of this role.
    pub fn font(self) -> FontId {
        let family = match self.weight {
            Weight::Regular => crate::theme::REGULAR,
            Weight::Medium => crate::theme::MEDIUM,
        };
        FontId::new(self.size, FontFamily::Name(family.into()))
    }
}

/// The Material 3 type scale with body at 14 px; titles and labels take the medium face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeScale {
    pub headline_medium: TypeRole,
    pub headline_small: TypeRole,
    pub title_large: TypeRole,
    pub title_medium: TypeRole,
    pub title_small: TypeRole,
    pub label_large: TypeRole,
    pub label_medium: TypeRole,
    pub label_small: TypeRole,
    pub body_large: TypeRole,
    pub body_medium: TypeRole,
    pub body_small: TypeRole,
}

pub const RADIUS: Radius = Radius {
    pane: 24,
    card: 16,
    large_action: 16,
    play: 20,
    chip: 8,
    dialog: 28,
    menu: 4,
    full: 255,
};

pub const SIZE: Size = Size {
    gap: 12.0,
    button: 40.0,
    large_action: 56.0,
    play: 64.0,
    chip: 32.0,
    search: 48.0,
    list_row: 56.0,
    list_row_one_line: 40.0,
    tree_row: 32.0,
    tab: 48.0,
    switch: [52.0, 32.0],
    slider_track: 16.0,
    slider_handle: [4.0, 44.0],
    icon_small: 18.0,
    icon: 24.0,
    focus_ring: 2.0,
    focus_gap: 2.0,
};

pub const TYPE_SCALE: TypeScale = {
    use Weight::{Medium, Regular};
    TypeScale {
        headline_medium: TypeRole::new(28.0, Regular),
        headline_small: TypeRole::new(24.0, Regular),
        title_large: TypeRole::new(22.0, Medium),
        title_medium: TypeRole::new(16.0, Medium),
        title_small: TypeRole::new(14.0, Medium),
        label_large: TypeRole::new(14.0, Medium),
        label_medium: TypeRole::new(12.0, Medium),
        label_small: TypeRole::new(11.0, Medium),
        body_large: TypeRole::new(16.0, Regular),
        body_medium: TypeRole::new(14.0, Regular),
        body_small: TypeRole::new(12.0, Regular),
    }
};

/// Everything a widget draws with, for one seed and theme.
///
/// The fields after `type_scale` are an adapter, removed in Task 8: the Graphite citrus token
/// names the views not yet moved onto the roles still read, each filled from a role.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub theme: Theme,
    pub seed: Color32,
    pub roles: Roles,
    pub radius: Radius,
    pub size: Size,
    pub type_scale: TypeScale,
    /// Adapter: the surface.
    pub ground: Color32,
    /// Adapter: panes, on surface container low.
    pub glass: Color32,
    /// Adapter: windows and expert views, on surface container high.
    pub window_glass: Color32,
    /// Adapter: the opaque fill of popups, menus and windows, surface container high.
    pub glass_on_ground: Color32,
    /// Adapter: outline variant.
    pub edge: Color32,
    /// Adapter: outline, for the edges that must show as a control (3:1).
    pub edge_strong: Color32,
    /// Adapter: the line between rows, outline variant.
    pub rule: Color32,
    /// Adapter: inputs and insets, surface container highest.
    pub well: Color32,
    /// Adapter: a selected row or segment, secondary container.
    pub selected: Color32,
    /// Adapter: surface container.
    pub raised: Color32,
    /// Adapter: a quiet button, surface container high.
    pub quiet: Color32,
    /// Adapter: on surface.
    pub text: Color32,
    /// Adapter: on surface.
    pub body: Color32,
    /// Adapter: on surface variant.
    pub muted: Color32,
    /// Adapter: primary and on primary.
    pub action: Color32,
    pub on_action: Color32,
    /// Adapter: the success and warning roles.
    pub ok: Color32,
    pub warn: Color32,
}

/// The roles of `seed` in `theme`, computed once per seed and theme and kept: views ask for them
/// many times a frame.
fn roles_of(seed: Color32, theme: Theme) -> Roles {
    static MADE: Mutex<Vec<(Color32, Theme, Roles)>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((.., roles)) = made.iter().find(|(s, t, _)| (*s, *t) == (seed, theme)) {
        return *roles;
    }
    let roles = scheme::roles(seed, theme == Theme::Dark);
    made.push((seed, theme, roles));
    roles
}

/// The tokens of `seed` in `theme`.
pub fn tokens(seed: Color32, theme: Theme) -> Tokens {
    let r = roles_of(seed, theme);
    Tokens {
        theme,
        seed,
        roles: r,
        radius: RADIUS,
        size: SIZE,
        type_scale: TYPE_SCALE,
        ground: r.surface,
        glass: r.surface_container_low,
        window_glass: r.surface_container_high,
        glass_on_ground: r.surface_container_high,
        edge: r.outline_variant,
        edge_strong: r.outline,
        rule: r.outline_variant,
        well: r.surface_container_highest,
        selected: r.secondary_container,
        raised: r.surface_container,
        quiet: r.surface_container_high,
        text: r.on_surface,
        body: r.on_surface,
        muted: r.on_surface_variant,
        action: r.primary,
        on_action: r.on_primary,
        ok: r.success,
        warn: r.warning,
    }
}

/// Where [`crate::theme::restyle`] keeps the seed applied to a context.
fn seed_id() -> Id {
    Id::unique("citrustool-seed")
}

/// The seed applied to `ctx`, Lime before any.
pub fn seed(ctx: &Context) -> Color32 {
    ctx.data(|d| d.get_temp::<Color32>(seed_id()))
        .unwrap_or(DEFAULT_SEED)
}

/// Keeps `seed` as the one applied to `ctx`.
pub(crate) fn remember_seed(ctx: &Context, seed: Color32) {
    ctx.data_mut(|d| d.insert_temp(seed_id(), seed));
}

/// The theme `ui` is drawn in (a part may draw in the other one).
pub fn theme_of(ui: &Ui) -> Theme {
    if ui.visuals().dark_mode {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// The tokens `ui` draws with: the context's seed in the theme of `ui`.
pub fn of(ui: &Ui) -> Tokens {
    tokens(seed(ui.ctx()), theme_of(ui))
}

/// The tokens of what lies on a picture's ground: the dark theme's, whose surface is neutral 6,
/// in both themes.
pub fn picture_tokens(ui: &Ui) -> Tokens {
    tokens(seed(ui.ctx()), Theme::Dark)
}

/// WCAG contrast ratio of two colours (alpha ignored).
pub fn contrast(fg: Color32, bg: Color32) -> f32 {
    scheme::contrast(fg, bg) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_adapter_comes_from_the_roles() {
        for (_, seed) in scheme::SEEDS {
            for theme in [Theme::Light, Theme::Dark] {
                let t = tokens(seed, theme);
                let r = scheme::roles(seed, theme == Theme::Dark);
                assert_eq!(t.roles, r);
                assert_eq!(t.ground, r.surface);
                assert_eq!(t.glass, r.surface_container_low);
                assert_eq!(t.window_glass, r.surface_container_high);
                assert_eq!(t.well, r.surface_container_highest);
                assert_eq!(t.selected, r.secondary_container);
                assert_eq!((t.action, t.on_action), (r.primary, r.on_primary));
                assert_eq!((t.ok, t.warn), (r.success, r.warning));
                assert_eq!((t.edge, t.rule), (r.outline_variant, r.outline_variant));
                // every token is opaque: nothing is laid over a ground any more
                for c in [t.glass, t.window_glass, t.glass_on_ground, t.well, t.edge] {
                    assert_eq!(c.a(), 255);
                }
            }
        }
    }

    #[test]
    fn the_shapes_and_type_are_material_3() {
        assert_eq!(
            (RADIUS.pane, RADIUS.large_action, RADIUS.chip, RADIUS.dialog),
            (24, 16, 8, 28)
        );
        assert_eq!(
            (
                SIZE.gap,
                SIZE.button,
                SIZE.large_action,
                SIZE.chip,
                SIZE.search
            ),
            (12.0, 40.0, 56.0, 32.0, 48.0)
        );
        let t = TYPE_SCALE;
        let sizes = [
            t.headline_medium,
            t.headline_small,
            t.title_large,
            t.title_medium,
            t.title_small,
            t.label_large,
            t.label_medium,
            t.label_small,
            t.body_large,
            t.body_medium,
            t.body_small,
        ]
        .map(|r| r.size);
        assert_eq!(
            sizes,
            [
                28.0, 24.0, 22.0, 16.0, 14.0, 14.0, 12.0, 11.0, 16.0, 14.0, 12.0
            ]
        );
        for title in [
            t.title_large,
            t.title_medium,
            t.title_small,
            t.label_large,
            t.label_small,
        ] {
            assert_eq!(title.weight, Weight::Medium);
        }
        assert_eq!(t.label_medium.weight, Weight::Medium);
        assert_eq!(t.body_medium.weight, Weight::Regular);
    }

    #[test]
    fn a_context_without_a_seed_is_lime() {
        let ctx = Context::default();
        assert_eq!(seed(&ctx), DEFAULT_SEED);
        let lemon = scheme::SEEDS[2].1;
        remember_seed(&ctx, lemon);
        assert_eq!(seed(&ctx), lemon);
    }
}
