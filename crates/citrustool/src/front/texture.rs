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

/// What a texture file is: "Model textures", "Layout images", "Packed images".
pub fn holder_word(holder: Holder) -> &'static str {
    match holder {
        Holder::Cgfx => "Model textures",
        Holder::Icon => "Title icon",
        Holder::Banner => "Title banner",
        Holder::Font => "Font",
        Holder::Ptcl => "Particle images",
        Holder::Clim | Holder::Flim => "Image",
        Holder::RawImage => "Raw image",
        Holder::PackedIcon => "Packed icon",
        Holder::PackedFont => "Packed font",
        Holder::PackedRawImage => "Packed raw image",
        Holder::Pattern => "Pattern",
        Holder::Darc => "Layout images",
        Holder::PackedDarc => "Packed images",
        Holder::PackedCgfx => "Packed model textures",
        Holder::Bch => "BCH",
        Holder::PackedBch => "Packed BCH",
    }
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
        let text = export_summary(&ExportReport::default(), Path::new("out"));
        assert!(text.contains("mipmaps"), "{text}");
    }
}
