//! `citrustool layeredfs`: a project's changes as a Luma3DS game-patching folder.

use std::io::{self, Write};
use std::path::Path;

use anyhow::Result;
use citrus_core::layeredfs::{export_layeredfs, plan_layeredfs};
use citrus_core::output::Cancel;
use citrus_core::project::{LoadedProject, MANIFEST};

/// `citrustool layeredfs`: writes `<output>/luma/titles/<TitleID>/`. Needs no keys.
pub fn run_layeredfs(project: &Path, output: &Path, force: bool) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let loaded = LoadedProject::load(project, &cancel)?;
    crate::build_cmd::note_ignored(&loaded);
    let plan = plan_layeredfs(&loaded)?;
    let mut err = io::stderr();
    for line in &plan.not_exported {
        writeln!(err, "not exported: {line}")?;
    }
    let manifest = project.join(MANIFEST);
    let summary = export_layeredfs(&loaded, &plan, output, &[&manifest], force, &cancel)?;
    let mut out = io::stdout();
    writeln!(
        out,
        "exported {} files ({} bytes) to {}",
        summary.files,
        summary.bytes,
        output.join(&summary.title_dir).display()
    )?;
    writeln!(
        out,
        "copy the luma folder to the root of the SD card and enable \"Enable game patching\" in the Luma3DS configuration (hold SELECT while powering on)"
    )?;
    Ok(())
}
