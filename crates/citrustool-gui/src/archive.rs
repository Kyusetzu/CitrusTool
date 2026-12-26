//! GARC archives in the file view: their entries' kinds, read in the background once an archive
//! is unfolded; the tool each entry opens in; and the Archives card of step 2 (an archive to a
//! folder of numbered files and back, with a dry run first).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc;

use citrus_core::output::Cancel;
use citrustool::front::archive_folder::FolderImport;
use citrustool::front::archives::{KindsKey, kinds_after_write, kinds_key};
use citrustool::front::files::{FileNode, FileState, flatten_all};
use citrustool::front::kinds::Category;

use crate::state::{FilesView, GuiState, Status};

/// How many archives have their kinds read at the same time.
const READS_AT_ONCE: usize = 2;

/// What a read of an archive's kinds hands back: its entries, what could not be read, and the
/// archive's key while its kind cache fits.
#[derive(Debug)]
pub struct Arrived {
    pub nodes: Vec<FileNode>,
    pub problem: Option<String>,
    pub key: Option<KindsKey>,
}

/// A read of an archive's kinds on its way, for the files view it was asked for. Dropping it
/// (the view closed or read again, the app gone) stops the read.
pub struct PendingRead {
    pub project: PathBuf,
    pub stamp: Option<std::time::SystemTime>,
    pub rx: mpsc::Receiver<Result<Arrived, String>>,
    pub cancel: Cancel,
}

impl Drop for PendingRead {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The entries of the GARC `path` with their kinds (from the cache, or read now), with the change
/// marks of `old` (its entries as the files read marked them) carried over; compared with the
/// archive's original again only when an entry is changed, for its pack members.
pub fn read_entries(
    project: &std::path::Path,
    path: &str,
    old: &[FileNode],
) -> Result<Arrived, String> {
    read_entries_until(project, path, old, &Cancel::default())
}

/// [`read_entries`], stopping once `cancel` says so.
pub fn read_entries_until(
    project: &std::path::Path,
    path: &str,
    old: &[FileNode],
    cancel: &Cancel,
) -> Result<Arrived, String> {
    let (mut nodes, read) =
        citrustool::front::archives::expand(project, path, cancel).map_err(|e| format!("{e:#}"))?;
    // a hashed FARC's members and a SARC's nameless ones show the names the project gives them
    citrustool::front::farc_names::show_in_kept(project, &mut nodes);
    citrustool::front::sarc_names::show_in_kept(project, &mut nodes, cancel);
    let changed: BTreeSet<&str> = old
        .iter()
        .filter(|n| n.state != FileState::Unchanged)
        .map(|n| n.path.as_str())
        .collect();
    if !changed.is_empty() {
        let packs = nodes
            .iter()
            .any(|n| changed.contains(n.path.as_str()) && !n.children.is_empty());
        if packs {
            citrustool::front::archives::mark_changed(project, path, &mut nodes);
        } else {
            for node in &mut nodes {
                if changed.contains(node.path.as_str()) {
                    node.state = FileState::Changed;
                }
            }
        }
    }
    // a cache that could not be written (a read-only project) is no problem of the entries:
    // the next unfold reads them again
    let problem = read.problem(path);
    let key = read
        .not_cached
        .is_none()
        .then(|| kinds_key(project, path))
        .flatten();
    Ok(Arrived {
        nodes,
        problem,
        key,
    })
}

/// The kinds of the members of every container of `tree` but a GARC (whose entries are read when
/// it is unfolded: it can hold thousands), read by the core kind pass and kept in its cache (a
/// fresh cache is taken as it is): the tools take those members by their kinds ([`route`])
/// instead of each walking the containers. Stops once `cancel` says so. The containers read,
/// their problems and their cache keys, as [`read_again`] gives them.
pub fn read_containers(
    project: &std::path::Path,
    tree: &mut [FileNode],
    cancel: &Cancel,
) -> (
    BTreeSet<String>,
    BTreeMap<String, String>,
    BTreeMap<String, KindsKey>,
) {
    let paths: Vec<String> = flatten_all(tree)
        .into_iter()
        .filter(|(n, inside)| {
            !inside
                && citrustool::front::files::is_container(n)
                && !citrustool::front::files::is_garc(n)
        })
        .map(|(n, _)| n.path.clone())
        .collect();
    let (mut done, mut problems, mut keys) = (BTreeSet::new(), BTreeMap::new(), BTreeMap::new());
    for path in paths {
        if cancel.is_cancelled() {
            break;
        }
        if citrustool::front::archives::fresh(project, &path) {
            done.insert(path.clone());
            if let Some(key) = kinds_key(project, &path) {
                keys.insert(path, key);
            }
            continue;
        }
        let Some(node) = find_mut(tree, &path) else {
            continue;
        };
        match read_entries_until(project, &path, &node.children, cancel) {
            Ok(arrived) => {
                citrustool::front::files::set_entries(node, arrived.nodes);
                if let Some(why) = arrived.problem {
                    problems.insert(path.clone(), why);
                }
                if let Some(key) = arrived.key {
                    keys.insert(path.clone(), key);
                }
                done.insert(path);
            }
            Err(why) => {
                problems.insert(path, why);
            }
        }
    }
    (done, problems, keys)
}

/// The tool sets of `view` take the entries of every archive in `tree` by what they hold, as the
/// tools read a member by its magic: models and textures in CGFX, images, fonts and particle
/// images to CitrusTool-Texture, streams, waves and sound archives to CitrusTool-Audio, messages
/// to CitrusTool-Text.
pub fn route(view: &mut FilesView, tree: &[FileNode]) {
    let all = flatten_all(tree);
    let loose: BTreeSet<&str> = all
        .iter()
        .filter(|(n, inside)| !inside && is_darc(n))
        .map(|(n, _)| n.path.as_str())
        .collect();
    let inside = all.iter().filter(|(_, inside)| *inside).map(|(n, _)| *n);
    route_nodes(view, inside, loose);
}

fn is_darc(node: &FileNode) -> bool {
    node.kind.as_ref().is_some_and(|k| k.format == "DARC")
}

/// Routes `nodes`, all inside containers: the DARCs first, so their own images know whether the
/// DARC went to a tool. `darcs`: the DARCs among the files that hold them.
fn route_nodes<'a>(
    view: &mut FilesView,
    nodes: impl Iterator<Item = &'a FileNode>,
    mut darcs: BTreeSet<&'a str>,
) {
    let (first, rest): (Vec<&FileNode>, Vec<&FileNode>) = nodes.partition(|n| is_darc(n));
    darcs.extend(first.iter().map(|n| n.path.as_str()));
    for node in first.into_iter().chain(rest) {
        route_one(view, node, &darcs);
    }
}

/// Whether a DARC node holds images CitrusTool-Texture reads, and layouts, by its own members' kinds
/// and names (as `TextureProject::files` and `layout_files` judge the DARC).
fn darc_holds(node: &FileNode) -> (bool, bool) {
    // its own members only: what a container inside it holds is that container's
    let all: Vec<_> = flatten_all(&node.children)
        .into_iter()
        .filter(|(m, _)| citrustool_archive::address::parent(&m.path) == Some(node.path.as_str()))
        .collect();
    let images = all.iter().any(|(m, _)| {
        m.kind.as_ref().is_some_and(|k| {
            k.format == "BCLIM"
                || (k.format == "BFLIM" && citrustool::front::kinds::texture_reads(k))
        })
    });
    let layouts = all
        .iter()
        .any(|(m, _)| m.path.to_ascii_lowercase().ends_with(".bclyt"));
    (images, layouts)
}

fn route_one(view: &mut FilesView, node: &FileNode, darcs: &BTreeSet<&str>) {
    let Some(kind) = &node.kind else {
        return;
    };
    let parent = citrustool_archive::address::parent(&node.path);
    // a layout opens with the archive around it; a DARC tells its own ([`darc_holds`])
    if kind.format == "BCLYT"
        && let Some(archive) = parent.filter(|p| !darcs.contains(p))
    {
        view.layout_files.insert(archive.to_string());
        return;
    }
    // an image of a DARC that opens in CitrusTool-Texture is one of the DARC's entries there,
    // as `TextureProject::files` lists it, not a file of its own
    let in_darc = parent.is_some_and(|p| {
        darcs.contains(p) && (view.texture_files.contains(p) || view.layout_files.contains(p))
    });
    if in_darc && matches!(kind.format, "BCLIM" | "BFLIM") {
        return;
    }
    let path = node.path.clone();
    match kind.format {
        "DARC" => {
            let (images, layouts) = darc_holds(node);
            if images {
                view.texture_files.insert(path.clone());
            }
            if layouts {
                view.layout_files.insert(path);
            }
        }
        // a BCH no tool reads (no compat value the samples have, or relocated), or one that
        // counts no model, texture or animation, opens in hex, as Model lists no such file
        "BCH"
            if citrustool::front::kinds::bch_unreadable(kind)
                || kind.category == Category::Model
                    && !citrustool::front::kinds::holds_models(kind) => {}
        // of a version that is not read: hex
        "GF model" if citrustool::front::kinds::gf_unreadable(kind) => {}
        "KCL" | "GF model" => {
            view.model_files.insert(path);
        }
        "GF motions" => {
            view.support_files.insert(path);
        }
        "CGFX" | "BCH" => match kind.category {
            Category::Model => {
                if citrustool::front::kinds::holds_textures(kind) {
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
        "BFLIM" if !citrustool::front::kinds::texture_reads(kind) => {}
        "CTPK" if !citrustool::front::kinds::holds_textures(kind) => {}
        "BCLIM" | "BFLIM" | "BCFNT" | "BCFNA" | "PTCL" | "CTPK" | "GF texture" => {
            view.texture_files.insert(path);
        }
        "BCSTM" | "BCWAV" | "BCWAR" | "BCSAR" | "MOFLEX" => {
            view.audio_files.insert(path);
        }
        "Table" | "BYML" | "KMP" => {
            view.plain_files.insert(path);
        }
        "MSBT" | "GF text" => {
            let changed = node.state != FileState::Unchanged;
            view.text_members
                .insert(path, (node.size.unwrap_or(0), changed));
        }
        _ => {}
    }
}

/// The entries of `arrived` in place of the archive's at `path` in `view`, routed to their tools.
fn take_in(view: &mut FilesView, path: &str, arrived: Arrived) {
    let Arrived {
        nodes,
        problem,
        key,
    } = arrived;
    // what the tools took of the archive before is taken again from what it holds now
    let prefix = format!("{path}::");
    let ours = |p: &String| p.starts_with(&prefix);
    view.text_members.retain(|p, _| !ours(p));
    // the rule sets were found by the text tool, not in the tree
    view.plain_files.retain(|p| !ours(p) || p.ends_with(".rst"));
    for set in [
        &mut view.texture_files,
        &mut view.layout_files,
        &mut view.audio_files,
        &mut view.model_files,
        &mut view.support_files,
    ] {
        set.retain(|p| !ours(p));
    }
    let loose = find(&view.tree, path).is_some_and(is_darc);
    if !loose {
        // its own layouts are told by the entries that arrived; a DARC's by the layout list
        view.layout_files.remove(path);
    }
    route_nodes(
        view,
        flatten_all(&nodes).into_iter().map(|(n, _)| n),
        loose.then_some(path).into_iter().collect(),
    );
    let Some(node) = find_mut(&mut view.tree, path) else {
        return;
    };
    citrustool::front::files::set_entries(node, nodes);
    view.changes = citrustool::front::files::changes_only(&view.tree);
    view.categories = crate::state::categories(&view.tree);
    view.kinds_read.insert(path.to_string());
    match key {
        Some(key) => view.kinds_keys.insert(path.to_string(), key),
        None => view.kinds_keys.remove(path),
    };
    match problem {
        Some(why) => view.archive_problems.insert(path.to_string(), why),
        None => view.archive_problems.remove(path),
    };
}

pub(crate) fn find_mut<'a>(nodes: &'a mut [FileNode], path: &str) -> Option<&'a mut FileNode> {
    for node in nodes {
        if node.path == path {
            return Some(node);
        }
        if !path.starts_with(node.path.as_str()) {
            continue;
        }
        if let Some(found) = find_mut(&mut node.children, path) {
            return Some(found);
        }
    }
    None
}

/// The node at `path` in `tree`, found along its path.
pub fn find<'a>(nodes: &'a [FileNode], path: &str) -> Option<&'a FileNode> {
    for node in nodes {
        if node.path == path {
            return Some(node);
        }
        if path.starts_with(node.path.as_str())
            && let Some(found) = find(&node.children, path)
        {
            return Some(found);
        }
    }
    None
}

/// The archive of a written member and its entry and sub-file, when `address` names one of
/// `archives`.
pub fn written_in(archives: &[String], address: &str) -> Option<(String, (usize, usize))> {
    let a = citrustool_archive::parse(address)?;
    archives
        .contains(&a.file)
        .then(|| (a.file.clone(), (a.entry, a.sub)))
}

/// Before the files are read again: the kind caches of the archives in `keys` take the written
/// members (`written`, addresses) without reading the other entries again.
pub fn after_writes(
    project: &std::path::Path,
    archives: &[String],
    keys: &BTreeMap<String, KindsKey>,
    written: &[String],
) {
    let mut by_archive: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for address in written {
        if let Some((file, at)) = written_in(archives, address) {
            by_archive.entry(file).or_default().push(at);
        }
    }
    for (file, subs) in by_archive {
        if let Some(&key) = keys.get(&file) {
            let _ = kinds_after_write(project, &file, key, &subs);
        }
    }
}

/// Puts the entries (with kinds and changes) of the archives in `read` below them in `tree`, as
/// a re-read of the files does for the archives unfolded before: from the kind cache when it
/// fits (the tree has them then), else read again.
pub fn read_again(
    project: &std::path::Path,
    tree: &mut [FileNode],
    read: &BTreeSet<String>,
) -> (
    BTreeSet<String>,
    BTreeMap<String, String>,
    BTreeMap<String, KindsKey>,
) {
    let mut done = BTreeSet::new();
    let mut problems = BTreeMap::new();
    let mut keys = BTreeMap::new();
    for path in read {
        let Some(node) = find_mut(tree, path) else {
            continue;
        };
        if citrustool::front::archives::fresh(project, path) {
            // the files read took the kinds and marked the changes
            done.insert(path.clone());
            if let Some(key) = kinds_key(project, path) {
                keys.insert(path.clone(), key);
            }
            continue;
        }
        match read_entries(project, path, &node.children) {
            Ok(arrived) => {
                citrustool::front::files::set_entries(node, arrived.nodes);
                if let Some(why) = arrived.problem {
                    problems.insert(path.clone(), why);
                }
                if let Some(key) = arrived.key {
                    keys.insert(path.clone(), key);
                }
                done.insert(path.clone());
            }
            Err(why) => {
                problems.insert(path.clone(), why);
            }
        }
    }
    (done, problems, keys)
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
        let old = find(&view.tree, path)
            .map(|n| n.children.clone())
            .unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let path_owned = path.to_string();
        let cancel = Cancel::default();
        let stop = cancel.clone();
        #[cfg(test)]
        let pause = self.archive_pause.clone();
        let work = {
            let project = project.clone();
            move || {
                #[cfg(test)]
                while pause.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                let _ = tx.send(read_entries_until(&project, &path_owned, &old, &stop));
            }
        };
        if self.archive_threads {
            std::thread::spawn(work);
        } else {
            work();
        }
        self.archive_reads.insert(
            path.to_string(),
            PendingRead {
                project,
                stamp,
                rx,
                cancel,
            },
        );
        self.poll_archives();
    }

    /// Whether the kinds of the archive at `path` are being read.
    pub fn archive_reading(&self, path: &str) -> bool {
        self.archive_reads.contains_key(path)
    }

    /// Takes the archive reads that arrived; true while some are still on their way. A read that
    /// stopped without an answer counts as read, with its problem, so it is not asked again.
    pub fn poll_archives(&mut self) -> bool {
        let mut arrived = Vec::new();
        // a read for a view closed or read again since is stopped
        let view = self.files.as_ref().map(|v| (v.project.clone(), v.stamp));
        self.archive_reads.retain(|_, read| {
            view.as_ref()
                .is_some_and(|(p, s)| *p == read.project && *s == read.stamp)
        });
        self.archive_reads
            .retain(|path, read| match read.rx.try_recv() {
                Ok(result) => {
                    arrived.push((path.clone(), read.project.clone(), read.stamp, result));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    arrived.push((
                        path.clone(),
                        read.project.clone(),
                        read.stamp,
                        Err("the read stopped".into()),
                    ));
                    false
                }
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

    /// A member of an archive of the open project was written at `address` (by a tool's save):
    /// the next files read takes it into the archive's kind cache.
    pub(crate) fn wrote_member(&mut self, address: &str) {
        let Some(view) = self.files.as_ref() else {
            return;
        };
        if written_in(&view.archives, address).is_some() {
            self.written_members.push(address.to_string());
        }
    }

    /// The files of the archive `archive` of `project` with edits not saved in a pane (a model's
    /// shown edits, a layout's and its drafts, an open text, a flow or plain text and their
    /// drafts, a sound's expert form, bytes typed in the hex editor and not written): an
    /// import into the archive lets go of them ([`GuiState::forget_archive`]), so Apply asks
    /// first.
    pub(crate) fn unsaved_in_archive(
        &self,
        project: &std::path::Path,
        archive: &str,
    ) -> Vec<String> {
        let inside = |path: &str| touched_by(path, archive);
        let models = self
            .model_panes
            .iter()
            .filter(|p| p.project == project)
            .filter_map(|p| p.open.as_ref())
            .filter(|o| !o.edits.is_empty())
            .map(|o| o.path.clone());
        let layouts = self
            .layout_panes
            .iter()
            .filter(|p| p.project == project)
            .filter_map(|p| p.open.as_ref())
            .filter(|o| o.unsaved())
            .map(|o| o.path.clone());
        let texts = self
            .texts
            .iter()
            .filter(|p| p.project == project)
            .filter_map(|p| p.open.as_ref())
            .filter(|o| o.unsaved() > 0)
            .map(|o| o.path.clone());
        let audio = self
            .audio_panes
            .iter()
            .filter(|p| p.project == project)
            .filter_map(|p| p.open.as_ref())
            .filter(|o| o.form.is_some() && o.form != o.form_fresh)
            .map(|o| o.path.clone());
        let layout_drafts = self
            .layout_panes
            .iter()
            .filter(|p| p.project == project)
            .flat_map(|p| p.drafts.keys().map(|(path, _)| path.clone()));
        let flows = self
            .texts
            .iter()
            .filter(|p| p.project == project)
            .flat_map(|t| {
                let open = t
                    .flow
                    .as_ref()
                    .filter(|f| f.unsaved())
                    .map(|f| f.path.clone());
                let plain = t
                    .plain
                    .as_ref()
                    .filter(|p| p.text != p.saved)
                    .map(|p| p.path.clone());
                open.into_iter()
                    .chain(plain)
                    .chain(t.flow_drafts.keys().cloned())
                    .chain(t.plain_drafts.keys().cloned())
                    .collect::<Vec<_>>()
            });
        let hex = self
            .hex
            .as_ref()
            .filter(|h| h.project == project && hex_typed(h))
            .map(|h| h.path.clone());
        let icons = self
            .texture_panes
            .iter()
            .filter(|p| p.project == project)
            .filter_map(|p| p.names.as_ref())
            .filter(|n| n.unsaved())
            .map(|n| n.path.clone());
        let mut out: Vec<String> = models
            .chain(icons)
            .chain(layouts)
            .chain(texts)
            .chain(audio)
            .chain(layout_drafts)
            .chain(flows)
            .chain(hex)
            .filter(|path| inside(path))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Lets go of what the panes hold of the archive or file `archive` of `project` (its entries'
    /// bytes, edits not saved): it changed on disk, so a pane reads it again when shown.
    pub(crate) fn forget_archive(&mut self, project: &std::path::Path, archive: &str) {
        let inside = |path: &str| touched_by(path, archive);
        if self
            .hex
            .as_ref()
            .is_some_and(|h| h.project == project && inside(&h.path))
        {
            self.hex = None;
        }
        for pane in self.model_panes.iter_mut().filter(|p| p.project == project) {
            if pane.open.as_ref().is_some_and(|o| inside(&o.path)) {
                pane.open = None;
            }
        }
        for pane in self
            .texture_panes
            .iter_mut()
            .filter(|p| p.project == project)
        {
            if pane.open.as_ref().is_some_and(|o| inside(&o.path)) {
                pane.open = None;
                pane.font_widths = None;
            }
            if pane.names.as_ref().is_some_and(|n| inside(&n.path)) {
                pane.names = None;
            }
        }
        for pane in self.audio_panes.iter_mut().filter(|p| p.project == project) {
            if pane.open.as_ref().is_some_and(|o| inside(&o.path)) {
                pane.open = None;
            }
        }
        for pane in self
            .layout_panes
            .iter_mut()
            .filter(|p| p.project == project)
        {
            if pane.open.as_ref().is_some_and(|o| inside(&o.path)) {
                pane.open = None;
            }
        }
        for pane in self.texts.iter_mut().filter(|p| p.project == project) {
            if pane.open.as_ref().is_some_and(|o| inside(&o.path)) {
                pane.open = None;
            }
            if pane.flow.as_ref().is_some_and(|f| inside(&f.path)) {
                pane.flow = None;
            }
            if pane.plain.as_ref().is_some_and(|p| inside(&p.path)) {
                pane.plain = None;
            }
            pane.flow_drafts.retain(|path, _| !inside(path));
            pane.plain_drafts.retain(|path, _| !inside(path));
        }
        for pane in self
            .layout_panes
            .iter_mut()
            .filter(|p| p.project == project)
        {
            pane.drafts.retain(|(path, _), _| !inside(path));
        }
    }
}

/// Whether writing the container `archive` changes what `path` holds: the container itself, a
/// member of it at any depth, or a container holding it (rebuilt around it).
fn touched_by(path: &str, archive: &str) -> bool {
    let below = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with("::"));
    path == archive || below(path, archive) || below(archive, path)
}

/// Whether the hex pane holds bytes typed and not written: they parse and would change the
/// file at the offset, or do not parse at all.
fn hex_typed(h: &crate::ui::OpenHex) -> bool {
    if h.input.trim().is_empty() {
        return false;
    }
    match citrustool::front::hex::parse_bytes(&h.input) {
        Ok(new) => citrustool::front::hex::patched(&h.bytes, h.offset, &new)
            .map_or(true, |out| out != h.bytes),
        Err(_) => true,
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
    /// The project whose last card job was cancelled (nothing was written).
    pub cancelled: Option<PathBuf>,
    /// Apply was asked for while these files of the archive have edits not saved in open
    /// panes: the card asks before the import lets go of them.
    pub ask_apply: Option<Vec<String>>,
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
    /// The container the card works on: the one chosen, or the explorer's open container (a
    /// file or a member holding one), or the nearest container holding the open member, or the
    /// project's first.
    pub fn card_archive(&self) -> Option<String> {
        let view = self.files_here()?;
        let container =
            |path: &str| find(&view.tree, path).is_some_and(citrustool::front::files::is_container);
        let chosen = self.archive_card.archive.trim();
        if !chosen.is_empty() && container(chosen) {
            return Some(chosen.to_string());
        }
        let mut at = view.selected.as_deref();
        while let Some(path) = at {
            if container(path) {
                return Some(path.to_string());
            }
            at = citrustool_archive::address::parent(path);
        }
        view.containers.first().cloned()
    }

    /// Whether `archive` is a GARC of the files read: its members are numbered entries.
    pub fn is_garc_file(&self, archive: &str) -> bool {
        self.files_here()
            .is_some_and(|v| v.archives.iter().any(|a| a == archive))
    }

    fn archive_start(
        &mut self,
        what: String,
        progress: Option<citrustool::deliver::Progress>,
        work: impl FnOnce(&Cancel) -> anyhow::Result<ArchiveDone> + Send + 'static,
    ) {
        let slot = self.archive_slot.clone();
        let garc = self
            .card_archive()
            .is_some_and(|archive| self.is_garc_file(&archive));
        self.archive_job = true;
        self.start_with(what, progress, move |cancel| {
            let done = work(cancel)?;
            let text = match &done {
                ArchiveDone::Exported(_, _, Status::Info(line) | Status::Error(line)) => {
                    line.clone()
                }
                ArchiveDone::Imported(_, _, _, report, applied) => {
                    import_line(report, *applied, garc)
                }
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
        self.archive_card.cancelled = None;
        self.archive_start(
            "write the archive to a folder".into(),
            None,
            move |cancel| {
                let out = std::path::Path::new(&output);
                let n = citrustool::front::archive_folder::to_folder(
                    &project, &archive, out, false, cancel,
                )?
                .files;
                let line = Status::Info(format!(
                    "{} written to {}",
                    citrustool::deliver::files_text(n),
                    out.display()
                ));
                Ok(ArchiveDone::Exported(project, archive, line))
            },
        );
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
        self.archive_card.cancelled = None;
        self.archive_card.ask_apply = None;
        let what = if apply {
            "write the folder into the archive"
        } else {
            "check the folder against the archive"
        };
        // packing Yaz0 again can take a while: the write shows how far it is
        let progress = citrustool::deliver::Progress::default();
        let shown = apply.then(|| progress.clone());
        #[cfg(test)]
        let pause = self.save_pause.clone();
        self.archive_start(what.into(), shown, move |cancel| {
            let report = |done: u64, total: u64| {
                progress.set_share(done, total);
                #[cfg(test)]
                while pause.load(std::sync::atomic::Ordering::SeqCst) && !cancel.is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                !cancel.is_cancelled()
            };
            let report = citrustool::front::archive_folder::from_folder_with(
                &project,
                &archive,
                std::path::Path::new(&folder),
                apply,
                cancel,
                &report,
            )?;
            Ok(ArchiveDone::Imported(
                project, archive, folder, report, apply,
            ))
        });
    }

    /// Takes a finished Archives card job's result (from [`GuiState::tick`]): `failed` is
    /// `Some(None)` when it was cancelled, else why it failed.
    pub(crate) fn archive_done(&mut self, failed: Option<Option<String>>) {
        let done = self.archive_slot.lock().ok().and_then(|mut s| s.take());
        match done {
            Some(ArchiveDone::Exported(project, archive, line)) => {
                self.archive_card.exported = Some((project, archive, line));
            }
            Some(ArchiveDone::Imported(project, archive, folder, report, applied)) => {
                let wrote = applied && report.written > 0;
                let written: Vec<String> = report
                    .changes
                    .iter()
                    .map(|name| format!("{archive}::{name}"))
                    .collect();
                if wrote {
                    // the archive changed on disk: the panes and the files read it again
                    self.forget_archive(&project, &archive);
                    for address in written {
                        // a pack member's entry holds it too
                        if let Some((entry, _)) = address.rsplit_once("::")
                            && entry.contains("::")
                        {
                            self.wrote_member(entry);
                        }
                        self.wrote_member(&address);
                    }
                }
                self.archive_card.import = Some((project, archive, folder, report, applied));
                if wrote {
                    self.refresh_files();
                }
            }
            None => match (failed, self.text_project()) {
                (Some(Some(why)), Some(project)) => {
                    self.archive_card.failed = Some((project, why));
                }
                (Some(None), Some(project)) => self.archive_card.cancelled = Some(project),
                _ => {}
            },
        }
    }
}

/// The line of a check or an import: "3 entries would change" or "3 entries written" for a
/// GARC (`garc`), "1 member would change" for any other container.
pub fn import_line(report: &FolderImport, applied: bool, garc: bool) -> String {
    let count = |n| {
        if garc {
            entries_text(n)
        } else {
            citrustool::front::text::count(n, "member", "members")
        }
    };
    let mut line = if applied {
        // the changes are the container's own members; `written` counts the top file's (one,
        // for a container held as a member)
        let written = if report.written > 0 {
            report.changes.len()
        } else {
            0
        };
        format!("{} written", count(written))
    } else if report.changes.is_empty() {
        "Nothing would change".to_string()
    } else {
        format!("{} would change", count(report.changes.len()))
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
#[cfg(test)]
pub type Pause = std::sync::Arc<std::sync::atomic::AtomicBool>;

#[cfg(test)]
mod touched {
    use super::touched_by;

    #[test]
    fn a_write_touches_the_container_its_members_and_those_holding_it() {
        let archive = "a/7::0000::in.sarc";
        assert!(touched_by(archive, archive));
        assert!(touched_by("a/7::0000::in.sarc::deep.bin", archive));
        assert!(touched_by("a/7::0000", archive), "rebuilt around it");
        assert!(touched_by("a/7", archive));
        assert!(
            !touched_by("a/7::0001", archive),
            "a sibling keeps its bytes"
        );
        assert!(!touched_by("a/7::0000::in.sarc2", archive));
        assert!(!touched_by("a/70", archive));
    }
}

/// A real check, run by hand on a copy of a project (its kind cache is written there):
/// `CITRUSTOOL_LOAD_PROJECT=<copy> cargo test --release -p citrustool-gui --lib
/// first_load_of_a_real_project -- --ignored --nocapture`. It prints counts and times only.
#[cfg(test)]
mod real_load {
    use super::*;

    #[test]
    #[ignore = "needs a copy of a real project in CITRUSTOOL_LOAD_PROJECT"]
    fn first_load_of_a_real_project() {
        let Some(project) = std::env::var_os("CITRUSTOOL_LOAD_PROJECT") else {
            return;
        };
        let project = std::path::PathBuf::from(project);
        let cancel = Cancel::default();
        let start = std::time::Instant::now();
        let loaded = citrus_core::project::LoadedProject::load(&project, &cancel).unwrap();
        let mut tree = citrustool::front::files::file_tree_until(&loaded, &cancel);
        let tree_time = start.elapsed();
        let containers = flatten_all(&tree)
            .into_iter()
            .filter(|(n, inside)| {
                !inside
                    && citrustool::front::files::is_container(n)
                    && !citrustool::front::files::is_garc(n)
            })
            .count();
        let t = std::time::Instant::now();
        let (read, problems, _) = read_containers(&project, &mut tree, &cancel);
        let kinds_time = t.elapsed();
        let t = std::time::Instant::now();
        let textures = citrustool_texture::project::TextureProject::open(&project)
            .map(|p| p.loose_files().len())
            .unwrap_or(0);
        let audio = citrustool_audio::project::AudioProject::open(&project)
            .map(|p| p.loose_files().len())
            .unwrap_or(0);
        let models = citrustool_model::project::ModelProject::open(&project)
            .map(|p| p.loose_files().len())
            .unwrap_or(0);
        let tools_time = t.elapsed();
        let members = flatten_all(&tree)
            .into_iter()
            .filter(|(_, inside)| *inside)
            .count();
        let caches = walkdir_count(&project.join(citrustool_archive::members::KINDS));
        println!(
            "tree {tree_time:.2?}, kinds of {containers} containers {kinds_time:.2?} ({} read, {} \
             problems), tools' own files {tools_time:.2?} ({textures} texture, {audio} audio, \
             {models} model), {members} members in the tree, {caches} kind cache files",
            read.len(),
            problems.len()
        );
    }

    fn walkdir_count(dir: &std::path::Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|e| {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    walkdir_count(&e.path())
                } else {
                    1
                }
            })
            .sum()
    }
}
