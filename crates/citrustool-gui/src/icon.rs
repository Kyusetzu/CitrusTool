//! The window icon: the CitrusTool logo in the variant that reads on the current theme (dark
//! marks on a light theme, light marks on a dark one). The PNGs are rendered from
//! `assets/logo/citrustool-{light,dark}.svg`.

use std::sync::Arc;

use eframe::egui::{IconData, Theme};

/// The logo for `theme`, decoded for the window.
pub fn window_icon(theme: Theme) -> Arc<IconData> {
    let png: &[u8] = match theme {
        Theme::Light => include_bytes!("../../../assets/logo/citrustool-light-256.png"),
        Theme::Dark => include_bytes!("../../../assets/logo/citrustool-dark-256.png"),
    };
    // the PNGs are part of the build, so a decoding failure is a broken checkout
    Arc::new(eframe::icon_data::from_png_bytes(png).expect("the logo PNGs are valid"))
}

/// Remembers the theme the window icon was last set for, so the icon is only sent again when
/// the theme changes.
#[derive(Debug, Default)]
pub struct WindowIcon {
    shown: Option<Theme>,
}

impl WindowIcon {
    /// The icon to send for `theme`, or `None` when the window already shows it.
    pub fn update(&mut self, theme: Theme) -> Option<Arc<IconData>> {
        if self.shown == Some(theme) {
            return None;
        }
        self.shown = Some(theme);
        Some(window_icon(theme))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mean brightness of the logo's opaque pixels.
    fn mark_brightness(icon: &IconData) -> u32 {
        let opaque: Vec<_> = icon.rgba.chunks(4).filter(|px| px[3] == 255).collect();
        assert!(!opaque.is_empty());
        opaque.iter().map(|px| u32::from(px[1])).sum::<u32>() / opaque.len() as u32
    }

    #[test]
    fn both_icons_decode_at_full_size() {
        for theme in [Theme::Light, Theme::Dark] {
            let icon = window_icon(theme);
            assert_eq!((icon.width, icon.height), (256, 256));
            assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        }
    }

    #[test]
    fn the_marks_contrast_with_the_theme() {
        assert!(mark_brightness(&window_icon(Theme::Light)) < 100);
        assert!(mark_brightness(&window_icon(Theme::Dark)) > 150);
    }

    #[test]
    fn the_icon_is_sent_again_only_when_the_theme_changes() {
        let mut icon = WindowIcon::default();
        assert!(icon.update(Theme::Dark).is_some());
        assert!(icon.update(Theme::Dark).is_none());
        assert!(icon.update(Theme::Light).is_some());
        assert!(icon.update(Theme::Light).is_none());
    }
}
