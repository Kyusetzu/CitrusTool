//! What every front end of CitrusTool-Texture shows the same way: the words for texture files
//! and the texts of an export or import.

use std::path::Path;

use citrustool_texture::folder::{ExportReport, ImportReport};
use citrustool_texture::project::{Holder, TextureProject};

use crate::front::text::count;

/// The project's textures.
pub fn open(dir: &Path) -> Result<TextureProject, citrustool_texture::TextureError> {
    TextureProject::open(dir)
}

/// Puts the file at `path` back as unpacked, and with a course model of Mario Kart 7 its `.div`
/// ([`citrustool_model::project::goes_back_with`]).
pub fn restore(
    project: &TextureProject,
    path: &str,
) -> Result<bool, citrustool_texture::TextureError> {
    let beside = citrustool_model::project::goes_back_with(&project.root, path);
    project.restore_with(path, &beside)
}

/// What a texture file is: "Model textures", "Layout images", "Packed images".
pub fn holder_word(holder: Holder) -> &'static str {
    match holder {
        Holder::Cgfx => "Model textures",
        Holder::Icon => "Title icon",
        Holder::Banner => "Title banner",
        Holder::Font => "Font",
        Holder::ArchiveFont => "Archive font",
        Holder::Ptcl => "Particle images",
        Holder::Clim | Holder::Flim => "Image",
        Holder::RawImage => "Raw image",
        Holder::PackedIcon => "Packed icon",
        Holder::PackedFont => "Packed font",
        Holder::PackedArchiveFont => "Packed archive font",
        Holder::PackedRawImage => "Packed raw image",
        Holder::Pattern => "Pattern",
        Holder::Darc => "Layout images",
        Holder::PackedDarc => "Packed images",
        Holder::PackedCgfx => "Packed model textures",
        Holder::Bch => "BCH",
        Holder::PackedBch => "Packed BCH",
        Holder::Ctpk => "Texture package",
        Holder::PackedCtpk => "Packed texture package",
        Holder::GfTexture => "GF texture",
        Holder::PackedGfTexture => "Packed GF texture",
    }
}

/// What an export says of the `n` GARCs it did not go into.
pub fn garcs_left(n: usize) -> String {
    format!(
        "{} left out: choose an archive, or a folder with archives, to export its textures",
        count(n, "GARC archive", "GARC archives")
    )
}

/// "Exported 412 textures of 30 files to out/", then the files that could not be read.
pub fn export_summary(report: &ExportReport, out: &Path) -> String {
    let mut text = format!(
        "exported {} of {} to {}\n",
        count(report.textures, "texture", "textures"),
        count(report.files, "file", "files"),
        out.display()
    );
    for (file, why) in &report.skipped {
        text.push_str(&format!("not exported: {file}: {why}\n"));
    }
    if report.garcs_left > 0 {
        text.push_str(&format!("note: {}\n", garcs_left(report.garcs_left)));
    }
    if report.textures == 0 {
        if report.files == 0 && report.skipped.is_empty() {
            text.push_str("no texture file matches\n");
        }
        return text;
    }
    text.push_str(
        "note: only the full-size image is exported; on import the mipmaps are rebuilt from it\n",
    );
    text.push_str(
        "note: alpha is exported as stored; many model textures use it as a mask, not as transparency\n",
    );
    text
}

/// What an import changes (dry run) or changed.
pub fn import_summary(report: &ImportReport, applied: bool) -> String {
    let mut text = String::new();
    for (png, texture) in &report.changes {
        text.push_str(&format!("{png} -> {texture}\n"));
    }
    for (png, why) in &report.refused {
        text.push_str(&format!("refused: {png}: {why}\n"));
    }
    text.push_str(&format!(
        "{} change, {} refused, {} unchanged\n",
        count(report.changes.len(), "texture", "textures"),
        report.refused.len(),
        report.unchanged
    ));
    if applied {
        text.push_str(&format!(
            "wrote {}\n",
            count(report.written.len(), "file", "files")
        ));
    } else if !report.changes.is_empty() {
        text.push_str("dry run: nothing was written (--apply writes)\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_says_mipmaps_are_rebuilt() {
        let mut report = ExportReport::default();
        let text = export_summary(&report, Path::new("out"));
        assert!(text.ends_with("no texture file matches\n"), "{text}");
        (report.files, report.textures) = (1, 2);
        let text = export_summary(&report, Path::new("out"));
        assert!(text.contains("mipmaps"), "{text}");
        assert!(!text.contains("matches"), "{text}");
    }
}
