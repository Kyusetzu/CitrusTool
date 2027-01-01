//! Shortcuts as this system names and sends them.

use eframe::egui::Modifiers;

/// A text that names a shortcut: `shortcut!("Save the file (", "+S)")` has Ctrl between its two
/// parts, and Cmd on macOS, where egui's command key is that one.
macro_rules! shortcut {
    ($before:literal, $after:literal) => {
        if cfg!(target_os = "macos") {
            concat!($before, "Cmd", $after)
        } else {
            concat!($before, "Ctrl", $after)
        }
    };
}

/// What goes with Tab and H: Ctrl everywhere, as macOS keeps Cmd Tab and Cmd H for itself.
pub const ALWAYS_CTRL: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::CTRL
} else {
    Modifiers::COMMAND
};

#[cfg(test)]
mod tests {
    #[test]
    fn every_text_names_the_key_of_this_system() {
        let here = shortcut!("Save (", "+S)");
        let mac = cfg!(target_os = "macos");
        assert_eq!(here, if mac { "Save (Cmd+S)" } else { "Save (Ctrl+S)" });

        // and none names Ctrl by itself, but for the two keys that keep it
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        sources(&src, &mut files);
        assert!(files.len() > 30);
        let mut left = Vec::new();
        for file in files.iter().filter(|f| !f.ends_with("keys.rs")) {
            let text = std::fs::read_to_string(file).unwrap();
            for (i, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                let kept = code.replace("Ctrl+Tab", "").replace("Ctrl+H", "");
                if kept.replace("Ctrl H", "").contains("Ctrl") {
                    left.push(format!("{}:{}: {line}", file.display(), i + 1));
                }
            }
        }
        assert!(left.is_empty(), "use shortcut!: {left:#?}");
    }
}
