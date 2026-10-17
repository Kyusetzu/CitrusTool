//! The extract and build requests: their default outputs, the build kinds a project allows, and
//! the action a request starts.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;
use citrus_core::project::{Container, MANIFEST, Manifest};

use crate::ops::{BuildOptions, Outcome};

/// How a build encrypts: as `build` does without a flag, `--no-crypto` or `--keep-crypto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    Auto,
    NoCrypto,
    KeepCrypto,
}

/// What a build produces: the project's own kind, or `--as cia` / `--as cci`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildKind {
    Same,
    Cia,
    Cci,
}

impl BuildMode {
    /// How a front end names this mode.
    pub fn label(self) -> &'static str {
        match self {
            BuildMode::Auto => "Automatic: unchanged parts keep the source's crypto",
            BuildMode::NoCrypto => "Unencrypted (for emulators such as AzaharPlus)",
            BuildMode::KeepCrypto => "Encrypted like the source",
        }
    }
    /// What a build in this mode gives the emulator, as one sentence for the dialog.
    pub fn outcome(self) -> &'static str {
        match self {
            BuildMode::Auto => {
                "Changed projects build unencrypted and run in the emulator; an unchanged one \
                 builds encrypted like the source, which the emulator cannot load."
            }
            BuildMode::NoCrypto => "Runs in the emulator.",
            BuildMode::KeepCrypto => {
                "Encrypted like the source: for a console; the emulator cannot load it."
            }
        }
    }
}

impl BuildKind {
    /// How a front end names this kind.
    pub fn label(self) -> &'static str {
        match self {
            BuildKind::Same => "The project's own kind",
            BuildKind::Cia => "CIA (installable)",
            BuildKind::Cci => "CCI (game card image)",
        }
    }
}

/// The names of the dialogs' fields, the same in every front end.
pub mod field {
    pub const OUTPUT: &str = "Output";
    pub const CRYPTO: &str = "Crypto";
    pub const BUILD_AS: &str = "Build as";
    pub const REPLACE: &str = "Replace";
    pub const VERIFY: &str = "Verify";
}

/// Every build mode, in the order a front end offers them.
pub const BUILD_MODES: [BuildMode; 3] =
    [BuildMode::Auto, BuildMode::NoCrypto, BuildMode::KeepCrypto];

/// The action a request starts: its title and the work.
pub type Action = (String, Box<dyn FnOnce(&Cancel) -> Result<Outcome> + Send>);

/// Extracting a title into a project folder.
#[derive(Debug, Clone)]
pub struct ExtractRequest {
    pub source: PathBuf,
    /// The project folder; a relative path is taken in the browsed folder.
    pub output: String,
    pub replace: bool,
}

impl ExtractRequest {
    /// Extracting `source` into `<stem>` beside it.
    pub fn new(source: &Path) -> ExtractRequest {
        let stem = source.file_stem().unwrap_or_default();
        ExtractRequest {
            source: source.to_path_buf(),
            output: source.with_file_name(stem).display().to_string(),
            replace: false,
        }
    }

    /// Where the output goes: a relative path is taken in `base`.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(&self.output)
    }

    /// The work, with the key file `keys`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        let (source, output, replace) = (self.source.clone(), self.output_in(base), self.replace);
        let name = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (
            format!("extract {name}"),
            Box::new(move |cancel: &Cancel| {
                crate::ops::extract(&source, &output, keys.as_deref(), replace, cancel)
            }),
        )
    }
}

/// Building a project.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub project: PathBuf,
    pub container: Container,
    /// The extension of a same-kind NCCH build: "cxi" or "cfa".
    pub ncch_ext: &'static str,
    /// The file to write; a relative path is taken in the browsed folder.
    pub output: String,
    /// The user changed `output`, so a kind change keeps it.
    pub edited: bool,
    pub mode: BuildMode,
    pub kind: BuildKind,
    pub replace: bool,
    pub verify: bool,
}

impl BuildRequest {
    /// Building `project` into `<project name>-build.<extension>` beside it: never the extracted
    /// source's own name (after `extract game.cia` the project is `game/`, and `game.cia` would be
    /// overwritten with "replace" on).
    pub fn new(project: &Path) -> Result<BuildRequest> {
        let manifest_path = project.join(MANIFEST);
        let text = citrus_core::project::read_manifest_text(project)
            .map_err(|err| anyhow!("{}: {err}", manifest_path.display()))?;
        let manifest = Manifest::from_toml(&text)
            .map_err(|err| anyhow!("{}: {err}", manifest_path.display()))?;
        let ncch_ext = match manifest.content.first() {
            Some(content) if content.ncch.kind == "CFA" => "cfa",
            _ => "cxi",
        };
        let mut request = BuildRequest {
            project: project.to_path_buf(),
            container: manifest.container,
            ncch_ext,
            output: String::new(),
            edited: false,
            mode: BuildMode::Auto,
            kind: BuildKind::Same,
            replace: false,
            verify: true,
        };
        request.default_output();
        Ok(request)
    }

    /// The kinds the project allows, as the CLI's `--as` rules.
    pub fn kinds(&self) -> Vec<BuildKind> {
        match self.container {
            Container::Cia => vec![BuildKind::Same, BuildKind::Cci],
            Container::Cci | Container::Ncch => vec![BuildKind::Same, BuildKind::Cia],
        }
    }

    /// Sets the kind; the output follows it unless the user edited it.
    pub fn set_kind(&mut self, kind: BuildKind) {
        self.kind = kind;
        self.default_output();
    }

    fn default_output(&mut self) {
        if self.edited {
            return;
        }
        let ext = match (self.kind, self.container) {
            (BuildKind::Cia, _) | (BuildKind::Same, Container::Cia) => "cia",
            (BuildKind::Cci, _) | (BuildKind::Same, Container::Cci) => "cci",
            (BuildKind::Same, Container::Ncch) => self.ncch_ext,
        };
        let name = self
            .project
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "build".into());
        self.output = self
            .project
            .with_file_name(format!("{name}-build.{ext}"))
            .display()
            .to_string();
    }

    /// Where the output goes: a relative path is taken in `base`.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(&self.output)
    }

    /// The `build` flags this request stands for.
    pub fn options(&self) -> BuildOptions {
        BuildOptions {
            force: self.replace,
            no_verify: !self.verify,
            no_crypto: self.mode == BuildMode::NoCrypto,
            keep_crypto: self.mode == BuildMode::KeepCrypto,
            as_cia: self.kind == BuildKind::Cia,
            as_cci: self.kind == BuildKind::Cci,
        }
    }

    /// The work, with the key file `keys`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        let options = self.options();
        let (project, output) = (self.project.clone(), self.output_in(base));
        let name = project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (
            format!("build {name}"),
            Box::new(move |cancel: &Cancel| {
                crate::ops::build(&project, &output, keys.as_deref(), options, cancel)
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crypto_choices_say_what_the_emulator_gets() {
        assert_eq!(
            BuildMode::Auto.outcome(),
            "Changed projects build unencrypted and run in the emulator; an unchanged one builds encrypted like the source, which the emulator cannot load."
        );
        assert_eq!(BuildMode::NoCrypto.outcome(), "Runs in the emulator.");
        assert_eq!(
            BuildMode::KeepCrypto.outcome(),
            "Encrypted like the source: for a console; the emulator cannot load it."
        );
    }

    #[test]
    fn build_choices_have_one_label_for_every_front_end() {
        assert_eq!(
            BuildMode::Auto.label(),
            "Automatic: unchanged parts keep the source's crypto"
        );
        assert_eq!(
            BuildMode::NoCrypto.label(),
            "Unencrypted (for emulators such as AzaharPlus)"
        );
        assert_eq!(BuildMode::KeepCrypto.label(), "Encrypted like the source");
        assert_eq!(BuildKind::Same.label(), "The project's own kind");
        assert_eq!(BuildKind::Cia.label(), "CIA (installable)");
        assert_eq!(BuildKind::Cci.label(), "CCI (game card image)");
    }
    use crate::front::testing::fixture;
    use citrus_core::test_support::cci::{CciSpec, build_cci};
    use citrus_core::test_support::ncch::dummy_keys;

    #[test]
    fn extract_defaults_to_the_stem_beside_the_source() {
        let request = ExtractRequest::new(Path::new("/x/game.cia"));
        assert_eq!(request.output, "/x/game");
        assert!(!request.replace);
    }

    #[test]
    fn build_offers_only_valid_kinds_and_safe_defaults() {
        let f = fixture();
        let keys = dummy_keys();
        std::fs::write(
            f.dir.path().join("card.cci"),
            build_cci(&CciSpec::sample(&keys)),
        )
        .unwrap();
        let cancel = Cancel::default();
        for (file, project) in [("card.cci", "cci-project"), ("app.cxi", "cxi-project")] {
            crate::ops::extract(
                &f.dir.path().join(file),
                &f.dir.path().join(project),
                Some(&f.keys),
                false,
                &cancel,
            )
            .unwrap();
        }
        for (project, kinds) in [
            ("project", vec![BuildKind::Same, BuildKind::Cci]),
            ("cci-project", vec![BuildKind::Same, BuildKind::Cia]),
            ("cxi-project", vec![BuildKind::Same, BuildKind::Cia]),
        ] {
            assert_eq!(
                BuildRequest::new(&f.dir.path().join(project))
                    .unwrap()
                    .kinds(),
                kinds
            );
        }
        let mut request = BuildRequest::new(&f.dir.path().join("cxi-project")).unwrap();
        assert!(
            request.output.ends_with("cxi-project-build.cxi"),
            "{}",
            request.output
        );
        request.set_kind(BuildKind::Cia);
        assert!(
            request.output.ends_with("cxi-project-build.cia"),
            "{}",
            request.output
        );
        request.output = "mine.cia".into();
        request.edited = true;
        request.set_kind(BuildKind::Same);
        assert_eq!(request.output, "mine.cia");
        assert_eq!(
            request.output_in(f.dir.path()),
            f.dir.path().join("mine.cia")
        );
    }

    #[test]
    fn cancelled_extract_writes_nothing() {
        let f = fixture();
        let request = ExtractRequest::new(&f.dir.path().join("game.cia"));
        let (_, action) = request.action(Some(f.keys.clone()), f.dir.path());
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(action(&cancel).is_err());
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn build_request_builds_identically() {
        let f = fixture();
        let request = BuildRequest::new(&f.dir.path().join("project")).unwrap();
        let (what, action) = request.action(Some(f.keys.clone()), f.dir.path());
        assert_eq!(what, "build project");
        let outcome = action(&Cancel::default()).unwrap();
        assert!(outcome.text.contains("identical to the source"));
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }
}
