//! How a front end marks the rows of a verify report: the text stays the CLI's, only its tone
//! changes, so a verdict can name its exceptions at a glance.

/// The tone of one report row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// An ordinary row (headings, good hashes, valid signatures, info text).
    Plain,
    /// A check that did not pass cleanly but is not a problem: an untrusted signer, a signature
    /// that needs patches, a check skipped for a missing key.
    Warn,
    /// A problem: a bad hash or a finding under "Problems".
    Error,
    /// The passing result line.
    Ok,
    /// The failing result line.
    Failed,
}

/// The tones of the rows of a verify report, one per line of `lines`.
pub fn verify_tones<S: AsRef<str>>(lines: &[S]) -> Vec<Tone> {
    let mut in_problems = false;
    lines
        .iter()
        .map(|line| {
            let line = line.as_ref();
            if !line.starts_with(' ') {
                in_problems = line == "Problems";
                return if line.starts_with("result: ok") {
                    Tone::Ok
                } else if line.starts_with("result: ") {
                    Tone::Failed
                } else {
                    Tone::Plain
                };
            }
            if in_problems {
                return Tone::Error;
            }
            // check rows are "  <object padded to 34><status>"
            let status = line.get(36..).unwrap_or("").trim();
            match status {
                "" | "good" | "valid" => Tone::Plain,
                s if s.starts_with("BAD") => Tone::Error,
                _ => Tone::Warn,
            }
        })
        .collect()
}

/// How many rows of a report with `tones` are exceptions (warnings or problems).
pub fn exceptions(tones: &[Tone]) -> usize {
    tones
        .iter()
        .filter(|tone| matches!(tone, Tone::Warn | Tone::Error))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(object: &str, status: &str) -> String {
        format!("  {object:<34}{status}")
    }

    #[test]
    fn verify_rows_get_their_tone() {
        let lines = vec![
            "Signatures".to_string(),
            row("TMD", "valid"),
            row("ticket", "invalid (needs signature patches to install)"),
            "Hashes".to_string(),
            row("content 0", "good"),
            row("content 1", "BAD"),
            row("ExeFS .code", "locked (missing slot0x25KeyX)"),
            "Problems".to_string(),
            "  hash: content 1 does not match the TMD".to_string(),
            "result: 1 problem(s)".to_string(),
        ];
        assert_eq!(
            verify_tones(&lines),
            [
                Tone::Plain,
                Tone::Plain,
                Tone::Warn,
                Tone::Plain,
                Tone::Plain,
                Tone::Error,
                Tone::Warn,
                Tone::Plain,
                Tone::Error,
                Tone::Failed,
            ]
        );
        assert_eq!(exceptions(&verify_tones(&lines)), 4);
    }

    #[test]
    fn a_passing_report_ends_ok() {
        let lines = [
            "Hashes".to_string(),
            row("content 0", "good"),
            "result: ok".into(),
        ];
        assert_eq!(verify_tones(&lines), [Tone::Plain, Tone::Plain, Tone::Ok]);
        assert_eq!(exceptions(&verify_tones(&lines)), 0);
    }
}
