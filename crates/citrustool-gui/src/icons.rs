//! Material Symbols Rounded, addressed by code point: egui has no ligatures, so every symbol
//! the GUI shows has a variant here with its code point from the official codepoints file.
//! `assets/fonts/cut.py` reads this table to cut the embedded fonts down to these symbols.
use eframe::egui::FontFamily;

use crate::theme::{SYMBOLS, SYMBOLS_FILLED};

/// The table: each line is `Variant = "symbol_name" code_point,`.
macro_rules! icons {
    ($($variant:ident = $name:literal $code:literal,)*) => {
        /// A Material Symbol the GUI shows.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($variant,)*
        }

        impl Icon {
            /// Every symbol, in table order.
            pub const ALL: &[Icon] = &[$(Icon::$variant,)*];

            /// The symbol's Material name, as in the codepoints file.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Icon::$variant => $name,)*
                }
            }

            /// The symbol's code point in both embedded fonts.
            pub const fn code_point(self) -> char {
                match self {
                    $(Icon::$variant => match char::from_u32($code) {
                        Some(c) => c,
                        None => panic!("not a code point"),
                    },)*
                }
            }
        }
    };
}

icons! {
    Add = "add" 0xe145,
    Animation = "animation" 0xe71c,
    ArrowBack = "arrow_back" 0xe5c4,
    ArrowDropDown = "arrow_drop_down" 0xe5c5,
    ArrowDropUp = "arrow_drop_up" 0xe5c7,
    ArrowRange = "arrow_range" 0xf69b,
    ArrowUpward = "arrow_upward" 0xe5d8,
    AutoAwesome = "auto_awesome" 0xe65f,
    CenterFocusStrong = "center_focus_strong" 0xe3b4,
    Chat = "chat" 0xe0c9,
    Check = "check" 0xe668,
    CheckBoxOutlineBlank = "check_box_outline_blank" 0xe835,
    CheckCircle = "check_circle" 0xf0be,
    ChevronLeft = "chevron_left" 0xe5cb,
    ChevronRight = "chevron_right" 0xe5cc,
    Close = "close" 0xe5cd,
    Code = "code" 0xe86f,
    Compress = "compress" 0xe94d,
    CreateNewFolder = "create_new_folder" 0xe2cc,
    DarkMode = "dark_mode" 0xe51c,
    Dashboard = "dashboard" 0xe871,
    DeployedCode = "deployed_code" 0xf720,
    Download = "download" 0xf090,
    Draft = "draft" 0xe66d,
    Edit = "edit" 0xf097,
    EditNote = "edit_note" 0xe745,
    Error = "error" 0xf8b6,
    ExpandMore = "expand_more" 0xe5cf,
    Folder = "folder" 0xe2c7,
    FolderOpen = "folder_open" 0xe2c8,
    FolderZip = "folder_zip" 0xeb2c,
    FontDownload = "font_download" 0xe167,
    FormatColorReset = "format_color_reset" 0xe23b,
    Gradient = "gradient" 0xe3e9,
    Hardware = "hardware" 0xea59,
    Help = "help" 0xe8fd,
    History = "history" 0xe8b3,
    HourglassTop = "hourglass_top" 0xea5b,
    Image = "image" 0xe3f4,
    Info = "info" 0xe88e,
    Inventory2 = "inventory_2" 0xe1a1,
    Key = "key" 0xe73c,
    Keyboard = "keyboard" 0xe312,
    Layers = "layers" 0xe53b,
    LeftPanelClose = "left_panel_close" 0xf717,
    LeftPanelOpen = "left_panel_open" 0xf716,
    Lightbulb = "lightbulb" 0xe90f,
    LightMode = "light_mode" 0xe518,
    Lock = "lock" 0xe899,
    Memory = "memory" 0xe322,
    Movie = "movie" 0xe404,
    MusicNote = "music_note" 0xe405,
    Palette = "palette" 0xe40a,
    Pause = "pause" 0xe034,
    PauseCircle = "pause_circle" 0xe1a2,
    Person = "person" 0xf0d3,
    PlayArrow = "play_arrow" 0xe037,
    RecordVoiceOver = "record_voice_over" 0xe91f,
    Refresh = "refresh" 0xe5d5,
    Remove = "remove" 0xe15b,
    RocketLaunch = "rocket_launch" 0xeb9b,
    Save = "save" 0xe161,
    SdCard = "sd_card" 0xe623,
    Search = "search" 0xef7a,
    Send = "send" 0xe163,
    SentimentVerySatisfied = "sentiment_very_satisfied" 0xe815,
    Settings = "settings" 0xe8b8,
    SportsEsports = "sports_esports" 0xea28,
    TaskAlt = "task_alt" 0xe2e6,
    Rotation3d = "3d_rotation" 0xe84d,
    Unarchive = "unarchive" 0xe169,
    Undo = "undo" 0xe166,
    Upload = "upload" 0xf09b,
    VerifiedUser = "verified_user" 0xf013,
    VolumeUp = "volume_up" 0xe050,
    Warning = "warning" 0xf083,
    Wifi = "wifi" 0xe63e,
}

/// The symbols whose filled cut draws the same as the outlined one (arrows, chevrons, check,
/// plus and the like). `cut.py` refuses to cut while this list is out of date.
pub const SAME_WHEN_FILLED: &[Icon] = &[
    Icon::Add,
    Icon::ArrowBack,
    Icon::ArrowDropDown,
    Icon::ArrowDropUp,
    Icon::ArrowRange,
    Icon::ArrowUpward,
    Icon::Check,
    Icon::CheckBoxOutlineBlank,
    Icon::ChevronLeft,
    Icon::ChevronRight,
    Icon::Close,
    Icon::Code,
    Icon::Compress,
    Icon::Download,
    Icon::ExpandMore,
    Icon::History,
    Icon::HourglassTop,
    Icon::MusicNote,
    Icon::Refresh,
    Icon::Remove,
    Icon::Search,
    Icon::TaskAlt,
    Icon::Undo,
    Icon::Upload,
    Icon::Wifi,
];

/// The font family and character that draw `icon`: outlined by default, `filled` for an active
/// or selected state. For the symbols in [`SAME_WHEN_FILLED`] both look the same, so an active or
/// selected state must also show in another way (a container, a colour and a word), never by the
/// fill alone.
pub fn glyph(icon: Icon, filled: bool) -> (FontFamily, char) {
    let family = if filled { SYMBOLS_FILLED } else { SYMBOLS };
    (FontFamily::Name(family.into()), icon.code_point())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn every_icon_has_a_glyph() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, false);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let mut missing = Vec::new();
        for &icon in Icon::ALL {
            for filled in [false, true] {
                let (family, c) = glyph(icon, filled);
                let font = egui::FontId::new(24.0, family);
                // the symbol families hold only their own font, so no fallback can stand in
                if !ctx.fonts_mut(|f| f.has_glyph(&font, c)) {
                    missing.push((icon.name(), filled));
                }
            }
        }
        assert!(missing.is_empty(), "no glyph for {missing:?}");
        // the check can fail: a letter and a symbol left out of the cut ("home") have no glyph
        for filled in [false, true] {
            let (family, _) = glyph(Icon::Add, filled);
            let font = egui::FontId::new(24.0, family);
            for absent in ['A', '\u{e9b2}'] {
                assert!(!ctx.fonts_mut(|f| f.has_glyph(&font, absent)), "{absent:?}");
            }
        }
    }

    #[test]
    fn the_same_when_filled_list_names_each_symbol_once() {
        let mut listed = SAME_WHEN_FILLED.to_vec();
        listed.sort_by_key(|i| i.name());
        listed.dedup();
        assert_eq!(listed.len(), SAME_WHEN_FILLED.len());
        // most symbols do change when filled, or the filled cut would be pointless
        assert!(SAME_WHEN_FILLED.len() < Icon::ALL.len() / 2);
    }

    #[test]
    fn names_and_code_points_are_unique() {
        let mut names: Vec<_> = Icon::ALL.iter().map(|i| i.name()).collect();
        let mut points: Vec<_> = Icon::ALL.iter().map(|i| i.code_point()).collect();
        names.sort_unstable();
        names.dedup();
        points.sort_unstable();
        points.dedup();
        assert_eq!(names.len(), Icon::ALL.len());
        assert_eq!(points.len(), Icon::ALL.len());
    }

    #[test]
    fn every_icon_is_used() {
        fn walk(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && path.file_name().is_some_and(|n| n != "icons.rs")
                {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut source = String::new();
        walk(&src, &mut source);
        let words: std::collections::HashSet<&str> = source
            .split("Icon::")
            .skip(1)
            .map(|rest| {
                let end = rest.find(|c: char| !c.is_alphanumeric());
                &rest[..end.unwrap_or(rest.len())]
            })
            .collect();
        let unused: Vec<String> = Icon::ALL
            .iter()
            .map(|icon| format!("{icon:?}"))
            .filter(|name| !words.contains(name.as_str()))
            .collect();
        assert!(unused.is_empty(), "remove and cut again: {unused:?}");
    }
}
