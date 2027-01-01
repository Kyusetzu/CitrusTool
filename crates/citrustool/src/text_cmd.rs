//! `citrustool text`: the game text of a project (CitrusTool-Text). Each command has a `*_text`
//! function the front ends reuse; the CLI prints its result.

use std::io::{self, Read, Write};
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::output::{WriteOptions, lies_inside, write_file_atomic};
use citrustool_model::ground::Window;
use citrustool_text::course::edit::Layer;
use citrustool_text::csv_io::{self, Scope};
use citrustool_text::flow;
use citrustool_text::lms::TextFile;
use citrustool_text::markup;
use citrustool_text::measure::measure;
use citrustool_text::project::TextProject;
use citrustool_text::search::{self, Query};

use crate::front::text::{class_word, count, fit_problems, fit_summary, open, save_summary};
use crate::front::{course, restore_line};

/// Which message of a file a command works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    Label(String),
    Index(usize),
}

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn part_of(project: &TextProject, file: &TextFile, part: Option<&str>) -> Result<Option<usize>> {
    let Some(name) = part else {
        return Ok(None);
    };
    match project.profile.part_index(name) {
        Some(p) if p < file.parts.len() => Ok(Some(p)),
        _ => bail!(
            "the file has no part {name:?}; its parts are {}",
            (0..file.parts.len())
                .map(|p| project.profile.part_name(p))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn index_of(file: &TextFile, part: usize, which: &Which) -> Result<usize> {
    let msbt = &file.parts[part];
    match which {
        Which::Index(i) if *i < msbt.messages.len() => Ok(*i),
        Which::Index(i) => bail!(
            "there is no message {i} (the part has {})",
            msbt.messages.len()
        ),
        Which::Label(label) => msbt
            .labels
            .iter()
            .position(|l| l.as_deref() == Some(label.as_str()))
            .ok_or_else(|| anyhow!("there is no message labelled {label:?}")),
    }
}

/// The text files with their class, part and message counts.
pub fn list_text(dir: &Path, class: Option<&str>) -> Result<String> {
    let project = open(dir)?;
    let mut out = format!("profile: {}\n", project.profile.name);
    let mut listed = 0;
    for entry in project.files() {
        if class.is_some_and(|id| entry.class.as_ref().is_none_or(|c| c.id != id)) {
            continue;
        }
        listed += 1;
        let facts = if !entry.editable() {
            "shown, not edited".to_string()
        } else {
            match project.load(&entry.path) {
                Ok(file) => {
                    let messages: usize = file.parts.iter().map(|p| p.messages.len()).sum();
                    let changed = if entry.changed { ", changed" } else { "" };
                    format!(
                        "{}, {}{changed}",
                        count(file.parts.len(), "part", "parts"),
                        count(messages, "message", "messages")
                    )
                }
                Err(err) => format!("cannot be read: {err}"),
            }
        };
        out.push_str(&format!(
            "{:<18} {}  {facts}\n",
            class_word(&entry),
            entry.path
        ));
    }
    out.push_str(&format!("{}\n", count(listed, "text file", "text files")));
    Ok(out)
}

pub fn run_list(dir: &Path, class: Option<&str>) -> Result<()> {
    print(list_text(dir, class)?)
}

/// Messages as markup, each with its fit check.
pub fn show_text(
    dir: &Path,
    file: &str,
    part: Option<&str>,
    which: Option<&Which>,
) -> Result<String> {
    let project = open(dir)?;
    let path = project.find(file)?;
    let text = project.load(&path)?;
    let part = part_of(&project, &text, part)?;
    let class = project.class_of(&path);
    let text_box = class.and_then(|c| c.text_box.as_ref());
    let font = class.and_then(|c| project.font(c));
    let mut out = format!(
        "{path} ({})\n",
        class.map_or("Text file", |c| c.label.as_str())
    );
    for (p, msbt) in text.parts.iter().enumerate() {
        if part.is_some_and(|only| only != p) {
            continue;
        }
        let only = match which {
            Some(which) => Some(index_of(&text, p, which)?),
            None => None,
        };
        for (i, message) in msbt.messages.iter().enumerate() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            let label = msbt.labels[i].as_deref().unwrap_or("-");
            out.push_str(&format!(
                "[{}] #{i} {label}\n",
                project.profile.part_name(p)
            ));
            for line in markup::print(message.tokens(), project.profile).split('\n') {
                out.push_str(&format!("  {line}\n"));
            }
            if let (Some(text_box), Some(font)) = (text_box, font.as_ref()) {
                let fit = measure(message.tokens(), project.profile, text_box, font);
                out.push_str(&format!("  fit: {}\n", fit_summary(&fit)));
                for problem in fit_problems(&fit) {
                    out.push_str(&format!("  ! {problem}\n"));
                }
            }
        }
    }
    Ok(out)
}

pub fn run_show(dir: &Path, file: &str, part: Option<&str>, which: Option<&Which>) -> Result<()> {
    print(show_text(dir, file, part, which)?)
}

/// The messages that match, one per line.
pub fn search_text(
    dir: &Path,
    query: &str,
    class: Option<&str>,
    part: Option<&str>,
    markup: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<String> {
    let project = open(dir)?;
    let part = match part {
        Some(name) => Some(
            project
                .profile
                .part_index(name)
                .ok_or_else(|| anyhow!("there is no part {name:?}"))?,
        ),
        None => None,
    };
    let query = Query {
        text: query.to_string(),
        class: class.map(str::to_string),
        part,
        markup,
    };
    let mut out = String::new();
    let summary = search::search(&project, &query, cancel, &mut |hit| {
        out.push_str(&format!(
            "{} [{}] #{} {}: {}\n",
            hit.path,
            project.profile.part_name(hit.part),
            hit.index,
            hit.label.as_deref().unwrap_or("-"),
            hit.line
        ));
    });
    for (path, why) in &summary.unreadable {
        out.push_str(&format!("not searched: {path}: {why}\n"));
    }
    if summary.cancelled {
        bail!("cancelled");
    }
    out.push_str(&format!(
        "{} in {}\n",
        count(summary.hits, "hit", "hits"),
        count(summary.files, "file", "files")
    ));
    Ok(out)
}

pub fn run_search(
    dir: &Path,
    query: &str,
    class: Option<&str>,
    part: Option<&str>,
    markup: bool,
) -> Result<()> {
    let cancel = citrus_core::output::Cancel::default();
    crate::signals::install(&cancel)?;
    print(search_text(dir, query, class, part, markup, &|| {
        cancel.is_cancelled()
    })?)
}

/// Writes the CSV and says how many messages it holds.
pub fn export_text(
    dir: &Path,
    output: &Path,
    class: Option<&str>,
    file: Option<&str>,
    replace: bool,
) -> Result<String> {
    let project = open(dir)?;
    let file = match file {
        Some(name) => Some(project.find(name)?),
        None => None,
    };
    let scope = Scope {
        class: class.map(str::to_string),
        file,
    };
    let report = csv_io::export(&project, &scope, output, replace)?;
    let mut out = format!(
        "exported {} to {}\n",
        count(report.rows, "message", "messages"),
        output.display()
    );
    for (path, why) in &report.unreadable {
        out.push_str(&format!("left out {path}: {why}\n"));
    }
    Ok(out)
}

pub fn run_export(
    dir: &Path,
    output: &Path,
    class: Option<&str>,
    file: Option<&str>,
    replace: bool,
) -> Result<()> {
    print(export_text(dir, output, class, file, replace)?)
}

/// What an import changes (dry run) or changed, and whether any row has an error.
pub fn import_text(dir: &Path, csv: &Path, apply: bool) -> Result<(String, bool)> {
    let project = open(dir)?;
    let report = csv_io::import(&project, csv, apply)?;
    let mut out = match report.changed.len() {
        1 => "1 message changes\n".to_string(),
        n => format!("{n} messages change\n"),
    };
    for error in &report.errors {
        out.push_str(&format!("error: line {}: {}\n", error.line, error.what));
    }
    for warning in &report.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    for path in &report.skipped_files {
        out.push_str(&format!("not written: {path} (a row has an error)\n"));
    }
    if apply {
        for path in &report.written {
            out.push_str(&format!("wrote {path}\n"));
        }
    } else if !report.changed.is_empty() {
        out.push_str("dry run: nothing was written; add --apply to write\n");
    }
    Ok((out, !report.errors.is_empty()))
}

pub fn run_import(dir: &Path, csv: &Path, apply: bool) -> Result<()> {
    let (out, errors) = import_text(dir, csv, apply)?;
    print(out)?;
    if errors {
        bail!("some rows have errors");
    }
    Ok(())
}

/// Sets one message from markup and saves the file.
pub fn set_text(
    dir: &Path,
    file: &str,
    part: Option<&str>,
    which: &Which,
    markup_text: &str,
) -> Result<String> {
    let project = open(dir)?;
    let path = project.find(file)?;
    let mut text = project.load(&path)?;
    let part = part_of(&project, &text, part)?.unwrap_or(0);
    let index = index_of(&text, part, which)?;
    let tokens = markup::parse(markup_text, project.profile)?;
    text.parts[part].messages[index].set_tokens(tokens);
    let report = project.save(&path, &text)?;
    let mut out = format!("saved {path}: {}\n", save_summary(&report));
    for warning in &report.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    let class = project.class_of(&path);
    if let (Some(text_box), Some(font)) = (
        class.and_then(|c| c.text_box.as_ref()),
        class.and_then(|c| project.font(c)),
    ) {
        let fit = measure(
            text.parts[part].messages[index].tokens(),
            project.profile,
            text_box,
            &font,
        );
        for problem in fit_problems(&fit) {
            out.push_str(&format!("warning: {problem}\n"));
        }
    }
    Ok(out)
}

pub fn run_set(
    dir: &Path,
    file: &str,
    part: Option<&str>,
    which: &Which,
    markup_text: &str,
) -> Result<()> {
    let markup_text = if markup_text == "-" {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        text.strip_suffix('\n').map(str::to_string).unwrap_or(text)
    } else {
        markup_text.to_string()
    };
    print(set_text(dir, file, part, which, &markup_text)?)
}

/// The lines too wide and the size warnings over the project; true when a file could not be read.
pub fn check_text(dir: &Path, class: Option<&str>) -> Result<(String, bool)> {
    let project = open(dir)?;
    let mut out = String::new();
    let (mut files, mut wide, mut sizes, mut unreadable) = (0, 0, 0, false);
    // Game Freak text only: pages fuller than the file's fullest, glyphs the font lacks
    let (mut full, mut glyphs) = (0, 0);
    for entry in project.files() {
        let Some(entry_class) = entry.class.as_ref().filter(|c| c.editable) else {
            continue;
        };
        if class.is_some_and(|id| id != entry_class.id) {
            continue;
        }
        files += 1;
        let text = match project.load(&entry.path) {
            Ok(text) => text,
            Err(err) => {
                out.push_str(&format!("error: {}: {err}\n", entry.path));
                unreadable = true;
                continue;
            }
        };
        if let (Some(text_box), Some(font)) =
            (entry_class.text_box.as_ref(), project.font(entry_class))
        {
            for (p, msbt) in text.parts.iter().enumerate() {
                for (i, message) in msbt.messages.iter().enumerate() {
                    let fit = measure(message.tokens(), project.profile, text_box, &font);
                    let over = fit.over_count();
                    if over > 0 {
                        wide += over;
                        let widest = fit
                            .pages
                            .iter()
                            .flatten()
                            .map(|l| l.width)
                            .max()
                            .unwrap_or(0);
                        out.push_str(&format!(
                            "{} [{}] #{i}: {} too wide (widest {widest} of {} px)\n",
                            entry.path,
                            project.profile.part_name(p),
                            count(over, "line", "lines"),
                            text_box.width
                        ));
                    }
                }
            }
        }
        // Game Freak text: changed lines against the file's own originals
        if text.is_gf() && entry.changed {
            match project.original(&entry.path) {
                Ok(Some(original)) => {
                    use citrustool_text::checks::{Rule, gf_box, gf_limits};
                    let font = project.gf_font();
                    let base = gf_box(&original, font);
                    for v in gf_limits(&text, &original, &base, font) {
                        match v.rule {
                            Rule::BoxWidth => wide += 1,
                            Rule::BoxLines => full += 1,
                            _ => glyphs += 1,
                        }
                        let i = v.message.unwrap_or(0);
                        out.push_str(&format!("{} #{i}: {}\n", entry.path, v.detail));
                    }
                }
                Err(err) => {
                    out.push_str(&format!("error: {}: its original: {err}\n", entry.path));
                    unreadable = true;
                }
                Ok(None) => {}
            }
        }
        if entry.changed {
            match project.report(&entry.path, &text) {
                Ok(report) => {
                    for warning in &report.warnings {
                        sizes += 1;
                        out.push_str(&format!("{}: {warning}\n", entry.path));
                    }
                }
                Err(err) => {
                    out.push_str(&format!("error: {}: its original: {err}\n", entry.path));
                    unreadable = true;
                }
            }
        }
    }
    let mut gf = String::new();
    if full > 0 {
        gf.push_str(&format!(
            ", {}",
            count(full, "page too full", "pages too full")
        ));
    }
    if glyphs > 0 {
        gf.push_str(&format!(
            ", {}",
            count(
                glyphs,
                "line with missing glyphs",
                "lines with missing glyphs"
            )
        ));
    }
    out.push_str(&format!(
        "checked {}: {} too wide{gf}, {}\n",
        count(files, "file", "files"),
        count(wide, "line", "lines"),
        count(sizes, "size warning", "size warnings")
    ));
    Ok((out, unreadable))
}

/// One line per known Game Freak code: number, name (or `-`), group, parameter counts, meaning.
pub fn codes_text() -> String {
    use citrustool_text::gfcodes;
    let mut out = String::new();
    for &(code, counts) in gfcodes::KNOWN {
        let (name, meaning) = gfcodes::name(code).unwrap_or(("-", ""));
        let counts: Vec<String> = counts.iter().map(u8::to_string).collect();
        let line = format!(
            "{code:04X}  {name:<20} {:<8} {:<7} {meaning}",
            gfcodes::group(code),
            counts.join(" or ")
        );
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str(&format!(
        "{} codes, {} with a name\n",
        gfcodes::KNOWN.len(),
        gfcodes::NAMED.len()
    ));
    out
}

pub fn run_codes() -> Result<()> {
    print(codes_text())
}

pub fn run_check(dir: &Path, class: Option<&str>) -> Result<()> {
    let (out, unreadable) = check_text(dir, class)?;
    print(out)?;
    if unreadable {
        bail!("some text files could not be read");
    }
    Ok(())
}

/// Puts the original of a file, or of one message, back.
pub fn restore_text(
    dir: &Path,
    file: &str,
    part: Option<&str>,
    which: Option<&Which>,
) -> Result<String> {
    let project = open(dir)?;
    // plain text files (.txt, packed XML) are no message files, so `find` does not know them
    let plain = Some(file.trim_start_matches("./"))
        .filter(|p| which.is_none() && (project.is_plain(p) || project.was_text(p)))
        .map(str::to_string);
    // an archive whose messages Text changed is kept whole by Text: it goes back whole
    let kept_archive = which.is_none()
        && dir
            .join(citrustool_text::project::ORIGINALS)
            .join(file)
            .is_file()
        && citrustool_archive::members::list(dir, file).is_ok();
    let path = match (which, plain) {
        (None, Some(plain)) => plain,
        _ if kept_archive => file.to_string(),
        _ => project.find(file)?,
    };
    match which {
        Some(which) => {
            let text = project.load(&path)?;
            let part = part_of(&project, &text, part)?.unwrap_or(0);
            let index = index_of(&text, part, which)?;
            let report = project.restore_message(&path, part, index)?;
            Ok(format!(
                "restored message {index} of {path}: {}\n",
                save_summary(&report)
            ))
        }
        None => {
            let restored = project.restore_file(&path)?;
            Ok(restore_line(dir, &path, restored, None))
        }
    }
}

pub fn run_restore(
    dir: &Path,
    file: &str,
    part: Option<&str>,
    which: Option<&Which>,
) -> Result<()> {
    print(restore_text(dir, file, part, which)?)
}

/// The title's names; with `language` and new ones, what changes, written with `apply`.
pub fn title(
    dir: &Path,
    language: Option<&str>,
    [short, long, publisher]: [Option<String>; 3],
    apply: bool,
) -> Result<String> {
    use citrustool_texture::smdh::{LANGUAGES, Title};
    let project = crate::front::texture::open(dir)?;
    let path = project
        .icon_path()
        .ok_or_else(|| anyhow::anyhow!("this project has no icon file"))?;
    let titles = project.titles(&path)?;
    let Some(language) = language else {
        let mut out = String::new();
        for (name, t) in LANGUAGES.iter().zip(&titles) {
            if *t != Title::default() {
                out.push_str(&format!(
                    "{name}: {} | {} | {}\n",
                    t.short,
                    t.long.replace('\n', " / "),
                    t.publisher
                ));
            }
        }
        return Ok(out);
    };
    let index = LANGUAGES
        .iter()
        .position(|l| l.eq_ignore_ascii_case(language))
        .ok_or_else(|| anyhow::anyhow!("{language} is none of: {}", LANGUAGES.join(", ")))?;
    let mut new = titles[index].clone();
    new.short = short.unwrap_or(new.short);
    new.long = long.unwrap_or(new.long);
    new.publisher = publisher.unwrap_or(new.publisher);
    if new == titles[index] {
        return Ok(format!("{language}: nothing changes\n"));
    }
    // a name too long is refused here as well, before the question of writing comes up
    let mut trial = std::fs::read(project.root.join(&path))?;
    citrustool_texture::smdh::set_title(&mut trial, index, &new)?;
    if !apply {
        return Ok(format!(
            "{language}: would change. Nothing written; --apply writes it\n"
        ));
    }
    project.save_titles(&path, &[(index, new)])?;
    Ok(format!(
        "{language}: changed. `citrustool texture restore` brings {path} back\n"
    ))
}

pub fn run_title(
    dir: &Path,
    language: Option<&str>,
    names: [Option<String>; 3],
    apply: bool,
) -> Result<()> {
    crate::stdout().write_all(title(dir, language, names, apply)?.as_bytes())?;
    Ok(())
}

fn target(text: &str) -> Result<u16> {
    if text == "end" {
        return Ok(flow::NOWHERE);
    }
    text.parse()
        .map_err(|_| anyhow!("{text} is no node: write a number or \"end\""))
}

fn way(t: u16) -> String {
    if t == flow::NOWHERE {
        "end".to_string()
    } else {
        t.to_string()
    }
}

/// A flow as lines.
pub fn flow_lines(f: &flow::Flow) -> String {
    let mut out = String::new();
    for (name, node) in &f.entries {
        out.push_str(&format!("entry {name}: node {node}\n"));
    }
    for (i, n) in f.nodes.iter().enumerate() {
        let ways: Vec<String> = f.targets(i).into_iter().map(way).collect();
        let ways = if ways.is_empty() {
            "end".to_string()
        } else {
            ways.join(", ")
        };
        let what = match n.kind {
            flow::Kind::Message => format!("file {} message {}", n.a, n.b),
            flow::Kind::Branch => format!("query {} ({}, {})", n.a, n.params[0], n.params[1]),
            flow::Kind::Event => format!("event {} ({}, {})", n.a, n.params[0], n.params[1]),
            _ => String::new(),
        };
        out.push_str(&format!("{i:>5} {:<8} -> {ways}  {what}\n", n.kind.word()));
    }
    out.push_str(&format!(
        "{}, {}\n",
        count(f.nodes.len(), "node", "nodes"),
        count(f.entries.len(), "entry", "entries")
    ));
    out
}

pub fn run_flow_show(dir: &Path, file: &str) -> Result<()> {
    print(flow_lines(&open(dir)?.flow(file)?.1))
}

fn flow_change(
    project: &TextProject,
    file: &str,
    old: &[u8],
    new: &[u8],
    what: String,
    apply: bool,
) -> Result<()> {
    if old == new {
        return print(format!("{what}: nothing changes\n"));
    }
    if !apply {
        return print(format!("{what}: not written; --apply writes it\n"));
    }
    project.save_flow(file, new)?;
    print(format!(
        "{what}. `citrustool text restore` brings the file back\n"
    ))
}

pub fn run_flow_edit(
    dir: &Path,
    file: &str,
    node: usize,
    next: Option<String>,
    case: Option<(usize, String)>,
    apply: bool,
) -> Result<()> {
    let project = open(dir)?;
    let (old, _) = project.flow(file)?;
    let edit = match (next, case) {
        (Some(t), _) => flow::FlowEdit::Next {
            node,
            target: target(&t)?,
        },
        (None, Some((case, t))) => flow::FlowEdit::Case {
            node,
            case,
            target: target(&t)?,
        },
        (None, None) => bail!("--next or --case with --to"),
    };
    let new = flow::apply(&old, &[edit])?;
    flow_change(&project, file, &old, &new, format!("node {node}"), apply)
}

/// The flags of `text flow add`.
pub struct NewNode {
    pub kind: String,
    pub variant: u8,
    pub next: String,
    pub cases: Vec<String>,
    pub a: u16,
    pub b: u16,
}

pub fn run_flow_add(dir: &Path, file: &str, new: NewNode, apply: bool) -> Result<()> {
    let kind = match new.kind.as_str() {
        "message" => flow::Kind::Message,
        "event" => flow::Kind::Event,
        "join" => flow::Kind::Join,
        "branch" => flow::Kind::Branch,
        other => bail!("{other} is no kind: message, event, join or branch"),
    };
    let project = open(dir)?;
    let (old, f) = project.flow(file)?;
    let cases = new
        .cases
        .iter()
        .map(|c| target(c))
        .collect::<Result<Vec<u16>>>()?;
    let node = flow::Node {
        kind,
        // a message, an entry and a join carry 0xFF there
        variant: if matches!(kind, flow::Kind::Message | flow::Kind::Join) {
            0xFF
        } else {
            new.variant
        },
        params: [0, 0],
        next: if kind == flow::Kind::Branch {
            flow::NOWHERE
        } else {
            target(&new.next)?
        },
        a: new.a,
        b: new.b,
        c: 0,
    };
    let bytes = flow::add_node(&old, &node, &cases)?;
    flow_change(
        &project,
        file,
        &old,
        &bytes,
        format!("node {} added", f.nodes.len()),
        apply,
    )
}

pub fn run_plain_list(dir: &Path) -> Result<()> {
    let files = open(dir)?.plain_files();
    let mut out = String::new();
    for f in &files {
        out.push_str(f);
        out.push('\n');
    }
    out.push_str(&format!(
        "{}\n",
        count(files.len(), "plain text file", "plain text files")
    ));
    print(out)
}

pub fn run_plain_show(dir: &Path, file: &str) -> Result<()> {
    let (text, ..) = open(dir)?.plain(file)?;
    print(text)
}

/// Draws the course layout `file` as a map into the PNG `out`; without `layers`, those a map
/// shows at first.
pub fn draw_map(
    dir: &Path,
    file: &str,
    out: &Path,
    layers: &[Layer],
    size: u32,
    light: bool,
    force: bool,
) -> Result<String> {
    // a build would take it into the game
    if lies_inside(dir, out)? {
        bail!(
            "{} lies inside the project: write it elsewhere",
            out.display()
        );
    }
    let edit = open(dir)?.course(file)?;
    let ground = course::ground_of(dir, file);
    let (low, high) = course::extent(&edit, ground.as_ref());
    let window = Window::around(low, high, size as usize, size as usize);
    let layers = if layers.is_empty() {
        &course::AT_FIRST[..]
    } else {
        layers
    };
    let image = course::picture(&edit, ground.as_ref(), window, !light, layers);
    let png = image.png()?;
    let options = WriteOptions {
        force,
        ..WriteOptions::default()
    };
    write_file_atomic(out, &[], options, |f| f.write_all(&png))?;
    let mut text = format!("{file}: drawn to {}\n", out.display());
    for &layer in layers {
        let n = edit.count(layer);
        text.push_str(&format!("  {}: {n}\n", course::word(layer)));
    }
    if ground.is_none() {
        text.push_str("  its collision file was not found: no ground\n");
    }
    Ok(text)
}

pub fn run_plain_map(
    dir: &Path,
    file: &str,
    out: &Path,
    layers: &[Layer],
    size: u32,
    light: bool,
    force: bool,
) -> Result<()> {
    print(draw_map(dir, file, out, layers, size, light, force)?)
}

pub fn run_plain_set(dir: &Path, file: &str, text: &Path, apply: bool) -> Result<()> {
    let project = open(dir)?;
    let new = std::fs::read_to_string(text).map_err(|e| anyhow!("{}: {e}", text.display()))?;
    let (_, encoding, _) = project.plain(file)?;
    // what the file cannot hold is refused before writing comes up
    if !project.check_plain(file, &new)? {
        return print(format!("{file}: nothing changes\n"));
    }
    let note = match project.plain_note(file, &new)? {
        Some(note) => format!("{note}\n"),
        None => String::new(),
    };
    if !apply {
        return print(format!(
            "{file}: would change ({}). Nothing written; --apply writes it\n{note}",
            encoding.name()
        ));
    }
    project.save_plain(file, &new)?;
    print(format!(
        "{file}: changed. `citrustool text restore` brings it back\n{note}"
    ))
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn text_codes_lists_every_known_code() {
        let out = codes_text();
        let known = citrustool_text::gfcodes::KNOWN.len();
        assert_eq!(out.lines().count(), known + 1);
        assert!(
            out.lines()
                .any(|l| l.starts_with("0100  trainer_name") && l.ends_with("Trainer name"))
        );
        assert!(
            out.lines()
                .any(|l| l.starts_with("1100  gender_branch") && l.contains("2 or 3"))
        );
        assert!(
            out.lines()
                .any(|l| l.starts_with("BE05  -") && l.contains("Control"))
        );
        assert!(out.ends_with(&format!("{known} codes, 52 with a name\n")));
    }

    #[test]
    fn gf_text_shows_sets_and_checks_by_address() {
        let garc = "0000/romfs/a/0/7/1";
        let gf = citrustool_text::testing::gf_text(&["Hello", "Bye"]);
        let bytes = citrustool_archive::testing::garc_bytes(0x0600, 4, &[vec![(0, gf, 0)]]);
        let dir = citrustool_text::testing::project_with(&[(garc, bytes)]);
        let path = format!("{garc}::0000");
        let shown = show_text(dir.path(), &path, None, None).unwrap();
        assert!(shown.contains("Bye"), "{shown}");
        set_text(dir.path(), &path, None, &Which::Index(1), "Later{pua:E07F}").unwrap();
        let shown = show_text(dir.path(), &path, None, None).unwrap();
        assert!(shown.contains("Later{pua:E07F}"), "{shown}");
        assert!(set_text(dir.path(), &path, None, &Which::Index(1), "{gf:7777}").is_err());
        let (report, _) = check_text(dir.path(), None).unwrap();
        assert!(!report.to_ascii_lowercase().contains("box"), "{report}");
        // the changed line is wider than any original line of its file (in characters: no font)
        assert!(
            report.contains("#1: wider than any original line of this file (6 > 5 characters)"),
            "{report}"
        );
        assert!(report.contains("1 line too wide"), "{report}");
    }

    #[test]
    fn restore_brings_a_plain_text_file_back() {
        let file = "0000/romfs/face/E00_m.txt";
        let bytes = b"// \x96\xda\r\nA=1\r\n".to_vec();
        let dir = citrustool_text::testing::project_with(&[(file, bytes.clone())]);
        let project = crate::front::text::open(dir.path()).unwrap();
        let (text, ..) = project.plain(file).unwrap();
        assert!(
            project
                .save_plain(file, &text.replace("A=1", "A=7"))
                .unwrap()
        );
        let line = restore_text(dir.path(), file, None, None).unwrap();
        assert_eq!(line, format!("restored {file} as unpacked\n"));
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bytes);
        let again = restore_text(dir.path(), file, None, None).unwrap();
        assert_eq!(again, format!("{file} is as unpacked already\n"));
        assert!(restore_text(dir.path(), "nothing.txt", None, None).is_err());
    }
}
