//! `citrustool verify`: structure, hashes, consistency and signatures of a CIA or NCCH.

use std::path::Path;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrus_core::verify::VerifyReport;

use crate::front::summary::Summary;
use crate::info_cmd::{inspect_opened, load_keys};
use crate::open_cmd::{is_container, open_input, supported_kind, verify_opened};

/// Why `verify` exits with a failure: the report found problems.
#[derive(Debug, thiserror::Error)]
#[error("verification found {0} problem(s)")]
pub struct VerifyFailed(pub usize);

/// `citrustool verify`: prints the report for the CIA or NCCH at `file`. Fails when it has findings;
/// invalid signatures alone do not fail.
pub fn run_verify(file: &Path, keys: Option<&Path>) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    crate::ops::print(crate::ops::verify(file, keys, &cancel)?)
}

/// The report `citrustool verify` prints for `file`, the failure it then exits with, and the
/// summary of the title (for a CIA, CCI or NCCH); a CIA's summary takes its signatures from the
/// verification.
pub(crate) fn verify_parts(
    file: &Path,
    keys: Option<&Path>,
    cancel: &Cancel,
) -> Result<(String, Option<anyhow::Error>, Option<Summary>)> {
    let kind = supported_kind(file)?;
    let (report, summary) = if is_container(kind) {
        let (opened, keys) = open_input(file, || load_keys(keys), |keys| keys)?;
        let report = verify_opened(&opened, &keys, cancel)?;
        let signatures = report.signatures.clone();
        let (_, summary) = inspect_opened(file, &opened, &keys, |_| Ok(signatures));
        (report, summary)
    } else {
        crate::plain_cmd::note_unused_keys(keys, kind);
        (crate::plain_cmd::verify(file, kind, cancel)?, None)
    };
    let failure = (!report.ok()).then(|| VerifyFailed(report.findings.len()).into());
    Ok((render_report(&report), failure, summary))
}

/// The text report: signatures, hashes, findings, notes, then the result line. A check row is the object
/// padded to 32 columns, two spaces and the status, so even a long object stays apart from it.
pub fn render_report(report: &VerifyReport) -> String {
    let mut out = String::from("Signatures\n");
    for check in &report.signatures {
        out += &format!("  {:<32}  {}\n", check.object, check.status);
    }
    out += "Hashes\n";
    for (region, outcome) in &report.hashes {
        out += &format!("  {region:<32}  {outcome}\n");
    }
    if !report.findings.is_empty() {
        out += "Problems\n";
        for finding in &report.findings {
            out += &format!("  {}: {}\n", finding.kind, finding.message);
        }
    }
    if !report.notes.is_empty() {
        out += "Notes\n";
        for note in &report.notes {
            out += &format!("  {note}\n");
        }
    }
    if report.ok() && report.skipped() > 0 {
        out += &format!(
            "result: ok ({} checks skipped: missing keys)\n",
            report.skipped()
        );
    } else if report.ok() {
        out += "result: ok\n";
    } else {
        out += &format!("result: {} problem(s)\n", report.findings.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::verify::CheckOutcome;

    #[test]
    fn long_objects_stay_apart_from_their_status() {
        let report = VerifyReport {
            hashes: vec![(
                "content 0000 a region with a really long name".to_string(),
                CheckOutcome::Good,
            )],
            signatures: Vec::new(),
            findings: Vec::new(),
            notes: Vec::new(),
        };
        let text = render_report(&report);
        assert!(
            text.contains("content 0000 a region with a really long name  good"),
            "{text}"
        );
        let short = VerifyReport {
            hashes: vec![("content 0".to_string(), CheckOutcome::Good)],
            signatures: Vec::new(),
            findings: Vec::new(),
            notes: Vec::new(),
        };
        // short objects keep the status in the column the CLI always used
        assert!(render_report(&short).contains(&format!("  {:<34}good", "content 0")));
    }
}
