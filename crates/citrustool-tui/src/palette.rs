//! Status colours that stay readable on the terminal's own background. The ANSI yellow and green
//! of light palettes are too pale on white, so a light terminal gets darker fixed 256-colour
//! tones instead.

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};

/// The terminal's background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    Dark,
    Light,
}

/// The ground from the `CITRUSTOOL_TUI_THEME` setting (`light` or `dark`), else from
/// `COLORFGBG` (`fg;bg` or `fg;default;bg`, where background 7 or 15 is light), else dark.
pub fn ground_from(colorfgbg: Option<&str>, setting: Option<&str>) -> Ground {
    match setting.map(str::trim) {
        Some("light") => return Ground::Light,
        Some("dark") => return Ground::Dark,
        _ => {}
    }
    match colorfgbg.and_then(|v| v.rsplit(';').next()).map(str::trim) {
        Some("7" | "15") => Ground::Light,
        _ => Ground::Dark,
    }
}

/// The ground of this terminal, read once from the environment.
pub fn ground() -> Ground {
    static GROUND: OnceLock<Ground> = OnceLock::new();
    *GROUND.get_or_init(|| {
        ground_from(
            std::env::var("COLORFGBG").ok().as_deref(),
            std::env::var("CITRUSTOOL_TUI_THEME").ok().as_deref(),
        )
    })
}

/// The three status styles.
#[derive(Debug, Clone, Copy)]
pub struct Styles {
    pub warn: Style,
    pub ok: Style,
    pub error: Style,
    /// A file editable as text: blue, the GUI's text tag.
    pub text_tag: Style,
    /// A file editable as textures: amber, the GUI's texture tag.
    pub texture_tag: Style,
}

/// The status styles for `ground`; warnings are bold too.
pub fn styles(ground: Ground) -> Styles {
    let (warn, ok, error) = match ground {
        Ground::Dark => (Color::Yellow, Color::Green, Color::Red),
        // xterm 256-colour tones: dark orange, dark green, dark red, all above 4.5:1 on white
        Ground::Light => (Color::Indexed(130), Color::Indexed(22), Color::Indexed(124)),
    };
    // light blue on deep blue, or deep blue on light blue (xterm 189/24 and 18/153)
    // dark amber on light amber, or the reverse (xterm 94/223 and 223/94)
    let (texture_fg, texture_bg) = match ground {
        Ground::Dark => (Color::Indexed(223), Color::Indexed(94)),
        Ground::Light => (Color::Indexed(94), Color::Indexed(223)),
    };
    let (tag_fg, tag_bg) = match ground {
        Ground::Dark => (Color::Indexed(189), Color::Indexed(24)),
        Ground::Light => (Color::Indexed(18), Color::Indexed(153)),
    };
    Styles {
        warn: Style::new().fg(warn).add_modifier(Modifier::BOLD),
        ok: Style::new().fg(ok),
        error: Style::new().fg(error),
        text_tag: Style::new().fg(tag_fg).bg(tag_bg),
        texture_tag: Style::new().fg(texture_fg).bg(texture_bg),
    }
}

/// The status styles of this terminal.
pub fn status() -> Styles {
    styles(ground())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ground_comes_from_the_setting_then_colorfgbg() {
        assert_eq!(ground_from(None, None), Ground::Dark);
        assert_eq!(ground_from(Some("15;0"), None), Ground::Dark);
        assert_eq!(ground_from(Some("0;15"), None), Ground::Light);
        assert_eq!(ground_from(Some("0;default;7"), None), Ground::Light);
        assert_eq!(ground_from(Some("0;15"), Some("dark")), Ground::Dark);
        assert_eq!(ground_from(None, Some("light")), Ground::Light);
        assert_eq!(ground_from(Some("garbage"), Some("purple")), Ground::Dark);
    }

    #[test]
    fn light_grounds_get_dark_tones() {
        use ratatui::style::Color;
        assert_eq!(styles(Ground::Dark).warn.fg, Some(Color::Yellow));
        assert_eq!(styles(Ground::Light).warn.fg, Some(Color::Indexed(130)));
        assert_eq!(styles(Ground::Light).ok.fg, Some(Color::Indexed(22)));
        assert_eq!(styles(Ground::Light).error.fg, Some(Color::Indexed(124)));
        assert!(
            styles(Ground::Light)
                .warn
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }
}
