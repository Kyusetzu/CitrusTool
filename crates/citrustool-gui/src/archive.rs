//! GARC archives in the file view: their entries' kinds, read in the background once an archive
//! is unfolded; the tool each entry opens in; and the Archives card of step 2 (an archive to a
//! folder of numbered files and back, with a dry run first).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use citrus_core::output::Cancel;
use citrustool::front::archive_folder::FolderImport;
use citrustool::front::files::{FileNode, flatten_all};
use citrustool::front::kinds::Category;

use crate::state::{FilesView, GuiState, Status};

/// How many archives have their kinds read at the same time.
const READS_AT_ONCE: usize = 2;

/// What a read of an archive's kinds hands back: its entries, and what could not be read.
#[derive(Debug)]
pub struct Arrived {
    pub nodes: Vec<FileNode>,
    pub problem: Option<String>,
}

/// A read of an archive's kinds on its way, for the files view it was asked for.
pub struct PendingRead {
    pub project: PathBuf,
    pub stamp: Option<std::time::SystemTime>,
    pub rx: mpsc::Receiver<Result<Arrived, String>>,
}

/// The entries of the GARC `path` with their kinds (from the cache, or read now) and which of
/// them differ from the archive's original.
pub fn read_entries(project: &std::path::Path, path: &str) -> Result<Arrived, String> {
    let (mut nodes, read) = citrustool::front::archives::expand(project, path, &Cancel::default())
        .map_err(|e| format!("{e:#}"))?;
    citrustool::front::archives::mark_changed(project, path, &mut nodes);
    // a cache that could not be written (a read-only project) is no problem of the entries:
    // the next unfold reads them again
    let problem = read.kinds.problem(path);
    Ok(Arrived { nodes, problem })
}

/// The tool sets of `view` take the entries of every archive in `tree` by what they hold, as the
/// tools read a member by its magic: models and textures in CGFX, images, fonts and particle
/// images to CitrusTool-Texture, streams, waves and sound archives to CitrusTool-Audio.
pub fn route(view: &mut FilesView, tree: &[FileNode]) {
    for (node, inside) in flatten_all(tree) {
        if inside {
            route_one(view, node);
        }
    }
}

fn route_one(view: &mut FilesView, node: &FileNode) {
    let Some(kind) = &node.kind else {
        return;
    };
    let path = node.path.clone();
    let textures = kind
        .detail
        .as_deref()
        .is_some_and(|d| d.contains("texture"));
    match kind.format {
        "CGFX" => match kind.category {
            Category::Model => {
                if textures {
                    view.texture_files.insert(path.clone());
                }
                view.model_files.insert(path);
            }
            Category::Texture => {
                view.texture_files.insert(path);
            }
            Category::Animation => {
                view.support_files.insert(path);
            }
            _ => {}
        },
        "BCLIM" | "BFLIM" | "BCFNT" | "PTCL" => {
            view.texture_files.insert(path);
        }
        "BCSTM" | "BCWAV" | "BCWAR" | "BCSAR" => {
            view.audio_files.insert(path);
        }
        _ => {}
    }
}

/// The entries of `arrived` in place of the archive's at `path` in `view`, routed to their tools.
fn take_in(view: &mut FilesView, path: &str, arrived: Arrived) {
    let Some(node) = find_mut(&mut view.tree, path) else {
        return;
    };
    node.children = arrived.nodes;
    let children = node.children.clone();
    for (node, _) in flatten_all(&children) {
        route_one(view, node);
    }
    view.changes = citrustool::front::files::changes_only(&view.tree);
    view.kinds_read.insert(path.to_string());
    match arrived.problem {
        Some(why) => view.archive_problems.insert(path.to_string(), why),
        None => view.archive_problems.remove(path),
    };
}

fn find_mut<'a>(nodes: &'a mut [FileNode], path: &str) -> Option<&'a mut FileNode> {
    for node in nodes {
        if node.path == path {
            return Some(node);
        }
        if node.dir
            && path.starts_with(&format!("{}/", node.path))
            && let Some(found) = find_mut(&mut node.children, path)
        {
            return Some(found);
        }
    }
    None
}

/// Puts the entries (with kinds and changes) of the archives in `read` below them in `tree`, as
/// a re-read of the files does for the archives unfolded before.
pub fn read_again(
    project: &std::path::Path,
    tree: &mut [FileNode],
    read: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeMap<String, String>) {
    let mut done = BTreeSet::new();
    let mut problems = BTreeMap::new();
    for path in read {
        let Some(node) = find_mut(tree, path) else {
            continue;
        };
        match read_entries(project, path) {
            Ok(arrived) => {
                node.children = arrived.nodes;
                if let Some(why) = arrived.problem {
                    problems.insert(path.clone(), why);
                }
                done.insert(path.clone());
            }
            Err(why) => {
                problems.insert(path.clone(), why);
            }
        }
    }
    (done, problems)
}

impl GuiState {
    /// Reads the kinds of the archive at `path` of the open files view, in the background (at
    /// once without `archive_threads`), unless they are read or being read.
    pub fn read_archive(&mut self, path: &str) {
        let Some(view) = self.files.as_ref() else {
            return;
        };
        if view.kinds_read.contains(path) {
            return;
        }
        let (project, stamp) = (view.project.clone(), view.stamp);
        if self
            .archive_reads
            .get(path)
            .is_some_and(|r| r.project == project && r.stamp == stamp)
        {
            return;
        }
        // a search unfolds every archive it matches: a few reads at a time, the rest are asked
        // for again once one ends
        if self.archive_reads.len() >= READS_AT_ONCE {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let path_owned = path.to_string();
        let pause = self.archive_pause.clone();
        let work = {
            let project = project.clone();
            move || {
                while pause.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                let _ = tx.send(read_entries(&project, &path_owned));
            }
        };
        if self.archive_threads {
            std::thread::spawn(work);
        } else {
            work();
        }
        self.archive_reads
            .insert(path.to_string(), PendingRead { project, stamp, rx });
        self.poll_archives();
    }

    /// Whether the kinds of the archive at `path` are being read.
    pub fn archive_reading(&self, path: &str) -> bool {
        self.archive_reads.contains_key(path)
    }

    /// Takes the archive reads that arrived; true while some are still on their way.
    pub fn poll_archives(&mut self) -> bool {
        let mut arrived = Vec::new();
        self.archive_reads
            .retain(|path, read| match read.rx.try_recv() {
                Ok(result) => {
                    arrived.push((path.clone(), read.project.clone(), read.stamp, result));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for (path, project, stamp, result) in arrived {
            // a read for a view read again since is of no use
            let Some(view) = self
                .files
                .as_mut()
                .filter(|v| v.project == project && v.stamp == stamp)
            else {
                continue;
            };
            match result {
                Ok(arrived) => take_in(view, &path, arrived),
                Err(why) => {
                    view.kinds_read.insert(path.clone());
                    view.archive_problems.insert(path, why);
                }
            }
            self.archives_generation += 1;
            *self.node_cache.borrow_mut() = None;
        }
        !self.archive_reads.is_empty()
    }
}

/// What the Archives card does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArchiveTask {
    #[default]
    ToFolder,
    FromFolder,
}

/// The Archives card's fields and last results.
#[derive(Debug, Clone, Default)]
pub struct ArchiveCard {
    pub task: ArchiveTask,
    /// The chosen GARC (project-relative); the explorer's selection when it is one.
    pub archive: String,
    pub output: String,
    pub folder: String,
    /// The last export: project, archive and line.
    pub exported: Option<(PathBuf, String, Status)>,
    /// The last check or import: project, archive, folder, what it found and whether applied.
    pub import: Option<(PathBuf, String, String, FolderImport, bool)>,
    pub failed: Option<(PathBuf, String)>,
}

/// What a finished Archives card job hands back.
#[derive(Debug, Clone)]
pub enum ArchiveDone {
    Exported(PathBuf, String, Status),
    Imported(PathBuf, String, String, FolderImport, bool),
}

/// "1 entry", "3 entries".
pub fn entries_text(n: usize) -> String {
    if n == 1 {
        "1 entry".into()
    } else {
        format!("{n} entries")
    }
}

impl GuiState {
    /// The archive the card works on: the one chosen, or the explorer's open GARC (or the
    /// archive of its open entry), or the project's first.
    pub fn card_archive(&self) -> Option<String> {
        let view = self.files_here()?;
        let chosen = self.archive_card.archive.trim();
        if !chosen.is_empty() && view.archives.iter().any(|a| a == chosen) {
            return Some(chosen.to_string());
        }
        let selected = view
            .selected
            .as_deref()
            .map(|s| s.split("::").next().unwrap_or(s));
        selected
            .filter(|s| view.archives.iter().any(|a| a == s))
            .map(str::to_string)
            .or_else(|| view.archives.first().cloned())
    }

    fn archive_start(
        &mut self,
        what: String,
        work: impl FnOnce(&Cancel) -> anyhow::Result<ArchiveDone> + Send + 'static,
    ) {
        let slot = self.archive_slot.clone();
        self.archive_job = true;
        self.start(what, move |cancel| {
            let done = work(cancel)?;
            let text = match &done {
                ArchiveDone::Exported(_, _, Status::Info(line) | Status::Error(line)) => {
                    line.clone()
                }
                ArchiveDone::Imported(_, _, _, report, applied) => import_line(report, *applied),
            };
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(done);
            }
            Ok(citrustool::ops::Outcome {
                text,
                ..Default::default()
            })
        });
    }

    /// Runs the card's task: writes the folder, or checks the folder against the archive.
    pub fn run_archive_card(&mut self) {
        match self.archive_card.task {
            ArchiveTask::ToFolder => self.archive_export(),
            ArchiveTask::FromFolder => self.archive_import(false),
        }
    }

    fn archive_export(&mut self) {
        let (Some(project), Some(archive)) = (self.text_project(), self.card_archive()) else {
            return;
        };
        let output = self.archive_card.output.trim().to_string();
        if output.is_empty() {
            return;
        }
        self.archive_card.failed = None;
        self.archive_start("write the archive to a folder".into(), move |cancel| {
            let out = std::path::Path::new(&output);
            let n = citrustool::front::archive_folder::to_folder(&project, &archive, out, cancel)?;
            let line = Status::Info(format!(
                "{} written to {}",
                citrustool::deliver::files_text(n),
                out.display()
            ));
            Ok(ArchiveDone::Exported(project, archive, line))
        });
    }

    /// Checks (or with `apply` writes) the card's folder into its archive.
    pub fn archive_import(&mut self, apply: bool) {
        let (Some(project), Some(archive)) = (self.text_project(), self.card_archive()) else {
            return;
        };
        let folder = self.archive_card.folder.trim().to_string();
        if folder.is_empty() {
            return;
        }
        self.archive_card.failed = None;
        let what = if apply {
            "write the folder into the archive"
        } else {
            "check the folder against the archive"
        };
        self.archive_start(what.into(), move |cancel| {
            let report = citrustool::front::archive_folder::from_folder(
                &project,
                &archive,
                std::path::Path::new(&folder),
                apply,
                cancel,
            )?;
            Ok(ArchiveDone::Imported(
                project, archive, folder, report, apply,
            ))
        });
    }

    /// Takes a finished Archives card job's result (from [`GuiState::tick`]).
    pub(crate) fn archive_done(&mut self, failed: Option<String>) {
        let done = self.archive_slot.lock().ok().and_then(|mut s| s.take());
        match done {
            Some(ArchiveDone::Exported(project, archive, line)) => {
                self.archive_card.exported = Some((project, archive, line));
            }
            Some(ArchiveDone::Imported(project, archive, folder, report, applied)) => {
                let wrote = applied && report.written > 0;
                self.archive_card.import = Some((project, archive, folder, report, applied));
                if wrote {
                    // the archive changed on disk: the files and the tools read it again
                    self.hex = None;
                    for pane in &mut self.model_panes {
                        pane.open = None;
                    }
                    for pane in &mut self.texture_panes {
                        pane.open = None;
                    }
                    self.refresh_files();
                }
            }
            None => {
                if let (Some(why), Some(project)) = (failed, self.text_project()) {
                    self.archive_card.failed = Some((project, why));
                }
            }
        }
    }
}

/// The line of a check or an import: "3 entries would change" or "3 entries written".
pub fn import_line(report: &FolderImport, applied: bool) -> String {
    let mut line = if applied {
        format!("{} written", entries_text(report.written))
    } else if report.changes.is_empty() {
        "Nothing would change".to_string()
    } else {
        format!("{} would change", entries_text(report.changes.len()))
    };
    if !report.refused.is_empty() {
        line.push_str(&format!(", {} refused", report.refused.len()));
    }
    if report.unchanged > 0 {
        line.push_str(&format!(", {} unchanged", report.unchanged));
    }
    line
}

/// A flag the reads wait on while it is set (tests hold a read with it).
pub type Pause = Arc<AtomicBool>;
