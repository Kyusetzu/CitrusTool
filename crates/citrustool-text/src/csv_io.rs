//! Export and import of a project's text as CSV (RFC 4180, UTF-8): one row per message and
//! part, with the columns `file,part,label,index,original,text`.

use citrus_core::output::lies_inside;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use crate::TextError;
use crate::bcfnt::FontWidths;
use crate::lms::TextFile;
use crate::markup;
use crate::measure::measure;
use crate::project::{TextEntry, TextProject};

/// The header row.
pub const COLUMNS: [&str; 6] = ["file", "part", "label", "index", "original", "text"];

/// What to export: everything, one class, or one file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scope {
    pub class: Option<String>,
    pub file: Option<String>,
}

/// The largest CSV written or read: all the text of a game in every language fits several times.
pub const MAX_CSV: u64 = 512 << 20;

/// Refuses a file inside the project: it would end up in a build.
fn outside_project(project: &TextProject, out: &Path) -> Result<(), TextError> {
    let inside = lies_inside(&project.root, out).map_err(|source| TextError::Io {
        path: project.root.clone(),
        source,
    })?;
    if inside {
        return Err(TextError::Project(format!(
            "{} is inside the project; export to a folder outside it",
            out.display()
        )));
    }
    Ok(())
}

/// One row an import changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRef {
    /// The CSV line the row starts on (1 is the header).
    pub line: usize,
    pub file: String,
    pub part: usize,
    pub index: usize,
}

/// One row an import cannot take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowError {
    pub line: usize,
    pub what: String,
}

/// What an import does (dry run) or did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportReport {
    pub changed: Vec<RowRef>,
    pub errors: Vec<RowError>,
    pub warnings: Vec<String>,
    /// Files written (only when applying).
    pub written: Vec<String>,
    /// Files left untouched because one of their rows has an error.
    pub skipped_files: Vec<String>,
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportReport {
    pub rows: usize,
    /// Files left out because they could not be read, with why.
    pub unreadable: Vec<(String, String)>,
}

/// Writes the CSV of `scope` to `out`.
pub fn export(
    project: &TextProject,
    scope: &Scope,
    out: &Path,
    replace: bool,
) -> Result<ExportReport, TextError> {
    outside_project(project, out)?;
    let mut report = ExportReport::default();
    // a BOM, so spreadsheets read the file as UTF-8
    let mut text = format!("\u{feff}{}", write_record(&COLUMNS));
    for entry in project.files() {
        let Some(class) = entry.class.as_ref().filter(|c| c.editable) else {
            continue;
        };
        if scope.class.as_ref().is_some_and(|id| *id != class.id)
            || scope.file.as_ref().is_some_and(|f| *f != entry.path)
        {
            continue;
        }
        let file = match project.load(&entry.path) {
            Ok(file) => file,
            Err(err) => {
                report
                    .unreadable
                    .push((entry.path.clone(), err.to_string()));
                continue;
            }
        };
        let original = match project.original(&entry.path) {
            Ok(original) => original.unwrap_or_else(|| file.clone()),
            Err(err) => {
                report
                    .unreadable
                    .push((entry.path.clone(), format!("its original: {err}")));
                continue;
            }
        };
        for (p, part) in file.parts.iter().enumerate() {
            let part_name = project.profile.part_name(p);
            for (i, message) in part.messages.iter().enumerate() {
                let before = original
                    .parts
                    .get(p)
                    .and_then(|o| o.messages.get(i))
                    .unwrap_or(message);
                let label = part.labels.get(i).cloned().flatten().unwrap_or_default();
                text.push_str(&write_record(&[
                    &entry.path,
                    &part_name,
                    &label,
                    &i.to_string(),
                    &markup::print(before.tokens(), project.profile),
                    &markup::print(message.tokens(), project.profile),
                ]));
                report.rows += 1;
            }
        }
    }
    if text.len() as u64 > MAX_CSV {
        return Err(TextError::format(
            "CSV",
            format!(
                "the text takes more than the {} MiB an import reads: export it in parts, by class \
                 or file",
                MAX_CSV >> 20
            ),
        ));
    }
    citrus_core::output::write_file_atomic(
        out,
        &[],
        citrus_core::output::WriteOptions {
            force: replace,
            private: false,
        },
        |w| w.write_all(text.as_bytes()),
    )?;
    Ok(report)
}

/// The project path a CSV's file column names, looked up once: there are many rows to a file.
fn resolve(files: &[TextEntry], found: &mut HashMap<String, String>, name: &str) -> String {
    if let Some(path) = found.get(name) {
        return path.clone();
    }
    let path = TextProject::find_in(files, name).unwrap_or_else(|_| name.to_string());
    found.insert(name.to_string(), path.clone());
    path
}

/// Reads the CSV at `csv` and, with `apply`, writes the files whose rows all take.
pub fn import(project: &TextProject, csv: &Path, apply: bool) -> Result<ImportReport, TextError> {
    let io = |source| TextError::Io {
        path: csv.to_path_buf(),
        source,
    };
    let mut text = String::new();
    let mut large = std::fs::metadata(csv).is_ok_and(|m| m.len() > MAX_CSV);
    if !large {
        use std::io::Read;
        std::fs::File::open(csv)
            .and_then(|f| f.take(MAX_CSV + 1).read_to_string(&mut text))
            .map_err(io)?;
        large = text.len() as u64 > MAX_CSV;
    }
    if large {
        let why = format!("the file is larger than {} MiB", MAX_CSV >> 20);
        return Err(TextError::format("CSV", why));
    }
    let separator = separator(&text);
    let mut records = Records::new(&text, separator);
    let (_, header) = records
        .next()
        .ok_or_else(|| TextError::format("CSV", "the file is empty"))??;
    let mut column = [0usize; 6];
    for (k, name) in COLUMNS.iter().enumerate() {
        column[k] = header
            .iter()
            .position(|h| h.trim() == *name)
            .ok_or_else(|| TextError::format("CSV", format!("there is no column `{name}`")))?;
    }
    let mut report = ImportReport::default();
    let mut files: BTreeMap<String, Option<TextFile>> = BTreeMap::new();
    let mut bad: BTreeSet<String> = BTreeSet::new();
    let mut touched: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen: HashMap<(String, usize, usize), usize> = HashMap::new();
    let mut fonts: HashMap<String, Option<FontWidths>> = HashMap::new();
    let widest = column.iter().copied().max().unwrap_or(0);
    let mut found = HashMap::new();
    let entries = project.files();
    for record in records {
        let (line, fields) = record?;
        if fields.len() == 1 && fields[0].trim().is_empty() {
            continue;
        }
        if fields.len() <= widest {
            report.errors.push(RowError {
                line,
                what: format!(
                    "the row has {} columns; the header has {}",
                    fields.len(),
                    header.len()
                ),
            });
            if let Some(path) = fields.get(column[0]) {
                bad.insert(resolve(&entries, &mut found, path));
            }
            continue;
        }
        let field = |k: usize| fields.get(column[k]).map(String::as_str).unwrap_or("");
        // a quote nobody closed where it belongs takes the rows after it into its cell
        let a_row = |line: &str| {
            let path = line.split(separator).next().unwrap_or("");
            path.contains('/') && entries.iter().any(|e| e.path == path)
        };
        if fields.iter().any(|f| f.lines().skip(1).any(a_row)) {
            return Err(TextError::format(
                "CSV",
                format!("a cell in line {line} holds whole rows of the table: a quote is missing"),
            ));
        }
        // the project-relative path as exported, or the RomFS path
        let path = resolve(&entries, &mut found, field(0));
        let mut fail = |what: String, bad: &mut BTreeSet<String>, loaded: bool| {
            report.errors.push(RowError { line, what });
            if loaded {
                bad.insert(path.clone());
            }
        };
        let file = files
            .entry(path.clone())
            .or_insert_with(|| project.load(&path).ok());
        let Some(file) = file.as_mut() else {
            fail(
                format!("`{path}` is not a text file of the project"),
                &mut bad,
                false,
            );
            continue;
        };
        let Some(part) = project
            .profile
            .part_index(field(1))
            .filter(|&p| p < file.parts.len())
        else {
            fail(
                format!("`{}` is not a part of `{path}`", field(1)),
                &mut bad,
                true,
            );
            continue;
        };
        let Some(index) = field(3)
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&i| i < file.parts[part].messages.len())
        else {
            fail(
                format!("`{}` is not a message index of `{path}`", field(3)),
                &mut bad,
                true,
            );
            continue;
        };
        let label = file.parts[part].labels[index].clone().unwrap_or_default();
        if !field(2).is_empty() && field(2) != label {
            fail(
                format!(
                    "the label `{}` does not match the file's `{label}`",
                    field(2)
                ),
                &mut bad,
                true,
            );
            continue;
        }
        if let Some(first) = seen.insert((path.clone(), part, index), line) {
            fail(format!("the same message as line {first}"), &mut bad, true);
            continue;
        }
        let message = &mut file.parts[part].messages[index];
        if markup::print(message.tokens(), project.profile) == field(5) {
            continue;
        }
        let tokens = match markup::parse(field(5), project.profile) {
            Ok(tokens) => tokens,
            Err(err) => {
                fail(err.to_string(), &mut bad, true);
                continue;
            }
        };
        message.set_tokens(tokens);
        // what has no place in the file says so before any encoding question
        if let Some(why) = file.parts[part].problem() {
            fail(why, &mut bad, true);
            continue;
        }
        if !file.parts[part]
            .encoding
            .can_encode(&file.parts[part].messages[index].plain_text())
        {
            fail(
                "the file stores only Latin-1 characters".into(),
                &mut bad,
                true,
            );
            continue;
        }
        if let Some(class) = project.class_of(&path) {
            if let Some(text_box) = &class.text_box {
                let font = fonts
                    .entry(class.id.clone())
                    .or_insert_with(|| project.font(class));
                if let Some(font) = font {
                    let fit = measure(
                        file.parts[part].messages[index].tokens(),
                        project.profile,
                        text_box,
                        font,
                    );
                    if fit.over_count() > 0 {
                        report.warnings.push(format!(
                            "line {line}: {} line(s) wider than {} px",
                            fit.over_count(),
                            text_box.width
                        ));
                    }
                }
            }
        }
        touched.entry(path.clone()).or_insert(line);
        report.changed.push(RowRef {
            line,
            file: path,
            part,
            index,
        });
    }
    for (path, first_line) in &touched {
        if bad.contains(path) {
            continue;
        }
        let Some(Some(file)) = files.get(path) else {
            continue;
        };
        let result = if apply {
            project.save(path, file)
        } else {
            project.report(path, file)
        };
        match result {
            Ok(saved) => {
                report
                    .warnings
                    .extend(saved.warnings.iter().map(|w| format!("{path}: {w}")));
                if apply {
                    report.written.push(path.clone());
                }
            }
            Err(err) => {
                report.errors.push(RowError {
                    line: *first_line,
                    what: err.to_string(),
                });
                bad.insert(path.clone());
            }
        }
    }
    report.skipped_files = bad.into_iter().collect();
    report.errors.sort_by_key(|e| e.line);
    Ok(report)
}

/// The fields of each record, with the line each starts on.
pub fn read_records(text: &str) -> Result<Vec<(usize, Vec<String>)>, TextError> {
    Records::new(text, ',').collect()
}

/// What separates the fields of an exported CSV now: a spreadsheet may save it with semicolons or
/// tabs. The one under which its first line names the columns, else a comma.
fn separator(text: &str) -> char {
    let names = |sep: char| {
        let first = Records::new(text, sep).next();
        first.and_then(Result::ok).is_some_and(|(_, fields)| {
            let has = |name: &&str| fields.iter().any(|f| f.trim() == *name);
            COLUMNS.iter().all(has)
        })
    };
    [',', ';', '\t']
        .into_iter()
        .find(|&sep| names(sep))
        .unwrap_or(',')
}

/// The records of a CSV one after the other: its text alone may take hundreds of MiB.
struct Records<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    separator: char,
    line: usize,
}

impl<'a> Records<'a> {
    fn new(text: &'a str, separator: char) -> Records<'a> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Records {
            chars: text.chars().peekable(),
            separator,
            line: 1,
        }
    }

    /// Quotes that are text in the row from line `start`, written without the quotes of a CSV
    /// around them: read on, they would swallow what comes after.
    fn misquoted(&self, start: usize) -> TextError {
        TextError::format(
            "CSV",
            format!(
                "the quotes in the row from line {start} are not written as in a CSV: save the \
                 table as CSV, with its text cells in quotes"
            ),
        )
    }
}

impl Iterator for Records<'_> {
    type Item = Result<(usize, Vec<String>), TextError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.chars.peek()?;
        let start = self.line;
        let mut fields = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        while let Some(c) = self.chars.next() {
            if quoted {
                match c {
                    '"' if self.chars.peek() == Some(&'"') => {
                        self.chars.next();
                        field.push('"');
                    }
                    '"' => {
                        quoted = false;
                        let next = self.chars.peek();
                        if next.is_some_and(|&c| c != self.separator && c != '\r' && c != '\n') {
                            return Some(Err(self.misquoted(start)));
                        }
                    }
                    // a line break in a field is \n, whatever the editor saved
                    '\r' => {
                        if self.chars.peek() != Some(&'\n') {
                            field.push('\n');
                        }
                    }
                    c => {
                        if c == '\n' {
                            self.line += 1;
                        }
                        field.push(c);
                    }
                }
                continue;
            }
            match c {
                '"' if field.is_empty() => quoted = true,
                c if c == self.separator => {
                    // a cell of a message holds no tab: these are cells and rows of the file
                    if self.separator == '\t' && field.contains('\t') && field.contains('\n') {
                        return Some(Err(self.misquoted(start)));
                    }
                    fields.push(std::mem::take(&mut field));
                }
                '\r' if self.chars.peek() == Some(&'\n') => {}
                '\n' => {
                    fields.push(field);
                    self.line += 1;
                    return Some(Ok((start, fields)));
                }
                c => field.push(c),
            }
        }
        if quoted {
            return Some(Err(TextError::format(
                "CSV",
                format!("a quoted field from line {start} is not closed"),
            )));
        }
        fields.push(field);
        Some(Ok((start, fields)))
    }
}

/// One CSV record, with a CRLF line end.
pub fn write_record(fields: &[&str]) -> String {
    let mut out = String::new();
    for (k, field) in fields.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        if field.contains([',', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&field.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
#[path = "csv_tests.rs"]
mod tests;
