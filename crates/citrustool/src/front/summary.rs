//! The three things a person wants to know about a title first, in plain language: what it is,
//! whether it runs in the emulator, and whether it installs on a console. Built from the same
//! inspection the report text comes from, never by reading that text.

use citrus_core::formats::ncch::NcchCrypto;
use citrus_core::info::{CciInfo, CiaInfo, NcchInfo};
use citrus_core::reader::signatures::{SignatureCheck, SignatureStatus};

use crate::front::title::{TitleKind, TitleLine, parse_file_name};

/// An answer: yes, no, or not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Yes,
    No,
    Unknown,
}

/// One answer with its headline and the reason for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readiness {
    pub ready: Ready,
    pub headline: String,
    pub reason: String,
}

impl Readiness {
    fn new(ready: Ready, headline: &str, reason: impl Into<String>) -> Readiness {
        Readiness {
            ready,
            headline: headline.to_string(),
            reason: reason.into(),
        }
    }
}

/// What a title is, whether it runs in the emulator, and whether it installs on a console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub title: TitleLine,
    pub emulator: Readiness,
    pub console: Readiness,
}

impl Summary {
    /// The summary as three text lines: `Title: …`, `Emulator: …`, `Console: …`.
    pub fn lines(&self) -> Vec<String> {
        let detail = self.title.detail();
        let title = if detail.is_empty() {
            self.title.name.clone()
        } else {
            format!("{} · {detail}", self.title.name)
        };
        vec![
            format!("Title: {title}"),
            format!(
                "Emulator: {}: {}",
                self.emulator.headline, self.emulator.reason
            ),
            format!(
                "Console: {}: {}",
                self.console.headline, self.console.reason
            ),
        ]
    }
}

/// The title line of the file `name` with the title ID and version from its headers.
fn title(name: &str, title_id: u64, version: Option<u16>) -> TitleLine {
    let parts = parse_file_name(name);
    TitleLine {
        name: parts.name,
        kind: Some(TitleKind::from_title_id(title_id)),
        title_id: Some(title_id),
        version,
        region: parts.region,
        project: false,
    }
}

/// Whether NCCHs run in the emulator: all unencrypted, or not, or not readable.
fn emulator<'a, E: std::fmt::Display + 'a>(
    ncchs: impl IntoIterator<Item = Result<&'a NcchInfo, &'a E>>,
    encrypted_layer: bool,
) -> Readiness {
    let encrypted = || {
        Readiness::new(
            Ready::No,
            "Not for the emulator yet",
            "contents are encrypted; unpack it, then build it For the emulator",
        )
    };
    if encrypted_layer {
        return encrypted();
    }
    let mut unreadable = None;
    let mut seen = false;
    for ncch in ncchs {
        seen = true;
        match ncch {
            Ok(ncch) if ncch.header.crypto() != NcchCrypto::None => return encrypted(),
            Ok(_) => {}
            Err(err) => {
                unreadable.get_or_insert_with(|| format!("{err:#}"));
            }
        }
    }
    if !seen {
        return Readiness::new(Ready::Unknown, "Unknown", "no contents to check");
    }
    match unreadable {
        Some(err) => Readiness::new(Ready::Unknown, "Unknown", err),
        None => Readiness::new(
            Ready::Yes,
            "Runs in the emulator",
            "all contents are unencrypted",
        ),
    }
}

/// The summary of a CIA, with its ticket and TMD signatures (or why they could not be read).
pub fn cia_summary(
    name: &str,
    info: &CiaInfo,
    signatures: Result<&[SignatureCheck], &str>,
) -> Summary {
    let encrypted_layer = info.contents.iter().any(|c| c.content.chunk.is_encrypted());
    let console = match signatures {
        Err(err) => Readiness::new(Ready::Unknown, "Unknown", err),
        Ok(checks) => {
            let failing: Vec<&str> = checks
                .iter()
                .filter(|c| c.object == "ticket" || c.object == "TMD")
                .filter(|c| c.status != SignatureStatus::Valid)
                .map(|c| c.object.as_str())
                .collect();
            if failing.is_empty() {
                Readiness::new(
                    Ready::Yes,
                    "Installs on a console",
                    "ticket and TMD carry Nintendo's signatures",
                )
            } else {
                Readiness::new(
                    Ready::No,
                    "Installs only with signature patches",
                    format!("not signed by Nintendo: {}", failing.join(" and ")),
                )
            }
        }
    };
    Summary {
        title: title(name, info.tmd.title_id, Some(info.tmd.title_version)),
        emulator: emulator(
            info.contents.iter().map(|c| c.ncch.as_ref()),
            encrypted_layer,
        ),
        console,
    }
}

/// The summary of a game card image.
pub fn cci_summary(name: &str, info: &CciInfo) -> Summary {
    Summary {
        title: title(name, info.header.media_id, Some(info.header.title_version)),
        emulator: emulator(info.partitions.iter().map(|(_, ncch)| ncch.as_ref()), false),
        console: Readiness::new(
            Ready::No,
            "Not installable as is",
            "a game card image; build it as CIA",
        ),
    }
}

/// The summary of a single NCCH.
pub fn ncch_summary(name: &str, info: &NcchInfo) -> Summary {
    Summary {
        title: title(name, info.header.program_id, None),
        emulator: emulator(
            std::iter::once(Ok::<_, &std::convert::Infallible>(info)),
            false,
        ),
        console: Readiness::new(
            Ready::No,
            "Not installable as is",
            "a single NCCH; build it as CIA",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::info::{inspect_cia, inspect_ncch_file};
    use citrus_core::reader::signatures::check_signatures;
    use citrus_core::reader::{CiaReader, NcchReader};
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

    #[test]
    fn an_encrypted_cia_says_what_it_needs() {
        let keys = dummy_keys();
        let bytes = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let cia = CiaReader::open(bytes.as_slice()).unwrap();
        let info = inspect_cia(&cia, &keys);
        let signatures = check_signatures(&cia, &keys).unwrap();
        let summary = cia_summary("game.cia", &info, Ok(&signatures));
        assert_eq!(summary.title.detail(), "Game · v2.3.0");
        assert_eq!(summary.emulator.ready, Ready::No);
        assert_eq!(summary.emulator.headline, "Not for the emulator yet");
        assert_eq!(
            summary.emulator.reason,
            "contents are encrypted; unpack it, then build it For the emulator"
        );
        assert_eq!(summary.console.ready, Ready::No);
        assert_eq!(
            summary.console.headline,
            "Installs only with signature patches"
        );
        assert!(
            summary
                .console
                .reason
                .starts_with("not signed by Nintendo: "),
            "{}",
            summary.console.reason
        );
        let lines = summary.lines();
        assert_eq!(lines[0], "Title: game · Game · v2.3.0");
        assert_eq!(
            lines[1],
            "Emulator: Not for the emulator yet: contents are encrypted; unpack it, then build it For the emulator"
        );
        assert!(lines[2].starts_with("Console: Installs only with signature patches: "));
    }

    #[test]
    fn unreadable_signatures_leave_the_console_open() {
        let keys = dummy_keys();
        let bytes = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let cia = CiaReader::open(bytes.as_slice()).unwrap();
        let summary = cia_summary("game.cia", &inspect_cia(&cia, &keys), Err("cut short"));
        assert_eq!(summary.console.ready, Ready::Unknown);
        assert_eq!(summary.lines()[2], "Console: Unknown: cut short");
    }

    #[test]
    fn a_cia_without_keys_still_gets_its_answers() {
        let keys = dummy_keys();
        let bytes = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let cia = CiaReader::open(bytes.as_slice()).unwrap();
        let none = citrus_core::keys::KeySet::default();
        let signatures = check_signatures(&cia, &none).unwrap();
        let summary = cia_summary("game.cia", &inspect_cia(&cia, &none), Ok(&signatures));
        assert_eq!(summary.title.detail(), "Game · v2.3.0");
        assert_eq!(summary.emulator.ready, Ready::No);
        assert_ne!(summary.console.ready, Ready::Unknown);
    }

    #[test]
    fn no_contents_means_no_answer() {
        let keys = dummy_keys();
        let bytes = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let cia = CiaReader::open(bytes.as_slice()).unwrap();
        let mut info = inspect_cia(&cia, &keys);
        info.contents.clear();
        let summary = cia_summary("game.cia", &info, Err("x"));
        assert_eq!(summary.emulator.ready, Ready::Unknown);
        assert_eq!(summary.emulator.reason, "no contents to check");
    }

    #[test]
    fn the_cli_builds_no_summary() {
        let f = crate::front::testing::fixture();
        let game = f.dir.path().join("game.cia");
        let (_, summary) = crate::info_cmd::info_parts(&game, Some(&f.keys), false).unwrap();
        assert!(summary.is_none());
    }

    #[test]
    fn a_single_ncch_is_not_installable() {
        let keys = dummy_keys();
        let bytes = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &keys);
        let ncch = NcchReader::open(bytes.as_slice(), &keys).unwrap();
        let summary = ncch_summary("app.cxi", &inspect_ncch_file(&ncch));
        assert_eq!(summary.console.ready, Ready::No);
        assert_eq!(
            summary.lines()[2],
            "Console: Not installable as is: a single NCCH; build it as CIA"
        );
    }

    #[test]
    fn info_and_verify_carry_the_summary() {
        let f = crate::front::testing::fixture();
        let game = f.dir.path().join("game.cia");
        let info = crate::ops::info(&game, Some(&f.keys)).unwrap();
        assert!(info.summary.is_some());
        let cancel = citrus_core::output::Cancel::default();
        let verify = crate::ops::verify(&game, Some(&f.keys), &cancel).unwrap();
        assert!(verify.summary.is_some());
        assert!(
            crate::ops::keys_status(Some(&f.keys))
                .unwrap()
                .summary
                .is_none()
        );
    }
}
