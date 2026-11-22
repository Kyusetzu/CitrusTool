//! How a front end marks the rows of a verify report: the text stays the CLI's, only its tone
//! changes, so a verdict can name its exceptions at a glance.

/// The tone of one report row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// An ordinary row (headings, good hashes, valid signatures, notes, info text).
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
    let (mut in_problems, mut in_notes) = (false, false);
    lines
        .iter()
        .map(|line| {
            let line = line.as_ref();
            if !line.starts_with(' ') {
                in_problems = line == "Problems";
                in_notes = line == "Notes";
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
            // notes are information, never a check
            if in_notes {
                return Tone::Plain;
            }
            // check rows are "  <object padded to 32>  <status>"; objects never hold two spaces
            let status = line
                .get(2..)
                .unwrap_or("")
                .split_once("  ")
                .map_or("", |(_, status)| status)
                .trim();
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

/// What follows a verdict for `count` exceptions: ", 1 exception", ", 3 exceptions" or nothing.
pub fn exception_suffix(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => ", 1 exception".to_string(),
        n => format!(", {n} exceptions"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(object: &str, status: &str) -> String {
        format!("  {object:<32}  {status}")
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
    fn long_object_names_keep_their_status() {
        let long = "content 0000 a region with a really long name";
        let lines = [
            "Hashes".to_string(),
            format!("  {long:<32}  BAD"),
            format!("  {long:<32}  good"),
            format!("  {:<32}  valid", "valid looking object"),
        ];
        assert_eq!(
            verify_tones(&lines),
            [Tone::Plain, Tone::Error, Tone::Plain, Tone::Plain]
        );
    }

    #[test]
    fn the_exception_count_reads_the_same_everywhere() {
        assert_eq!(exception_suffix(0), "");
        assert_eq!(exception_suffix(1), ", 1 exception");
        assert_eq!(exception_suffix(3), ", 3 exceptions");
    }

    #[test]
    fn notes_are_plain() {
        let lines = [
            "Notes".to_string(),
            "  data after the last partition (16 bytes)".to_string(),
            // a note is free text: two spaces in it do not make a status
            "  a note  with BAD spacing".to_string(),
            "result: ok".into(),
        ];
        assert_eq!(
            verify_tones(&lines),
            [Tone::Plain, Tone::Plain, Tone::Plain, Tone::Ok]
        );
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
