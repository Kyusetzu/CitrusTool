//! `citrustool verify`: structure, hashes, consistency and signatures of a CIA.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow};
use citrus_core::io::FileSource;
use citrus_core::output::Cancel;
use citrus_core::reader::CiaReader;
use citrus_core::verify::{VerifyReport, verify_cia};

use crate::info_cmd::load_keys;

/// Why `verify` exits with a failure: the report found problems.
#[derive(Debug, thiserror::Error)]
#[error("verification found {0} problem(s)")]
pub struct VerifyFailed(pub usize);

/// `citrustool verify`: prints the report for the CIA at `file`. Fails when it has findings;
/// invalid signatures alone do not fail.
pub fn run_verify(file: &Path, keys: Option<&Path>) -> Result<()> {
    let source =
        FileSource::open(file).map_err(|err| anyhow!("cannot open {}: {err}", file.display()))?;
    let cia = CiaReader::open(source)?;
    let keys = load_keys(keys)?;
    let cancel = Cancel::default();
    let handler = cancel.clone();
    ctrlc::set_handler(move || handler.cancel())
        .map_err(|err| anyhow!("cannot install the Ctrl+C handler: {err}"))?;
    let report = verify_cia(&cia, &keys, &cancel)?;
    io::stdout().write_all(render_report(&report).as_bytes())?;
    if report.ok() {
        Ok(())
    } else {
        Err(VerifyFailed(report.findings.len()).into())
    }
}

/// The text report: signatures, hashes, findings, then the result line.
pub fn render_report(report: &VerifyReport) -> String {
    let mut out = String::from("Signatures\n");
    for check in &report.signatures {
        out += &format!("  {:<34}{}\n", check.object, check.status);
    }
    out += "Hashes\n";
    for (region, outcome) in &report.hashes {
        out += &format!("  {region:<34}{outcome}\n");
    }
    if !report.findings.is_empty() {
        out += "Problems\n";
        for finding in &report.findings {
            out += &format!("  {}: {}\n", finding.kind, finding.message);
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
