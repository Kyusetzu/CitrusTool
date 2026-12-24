//! The Sounds tab's tree of a sound archive (BCSAR) or a wave archive (BCWAR): its rows by kind,
//! the lines shown for a filter and the folds (worked out when they change, not every frame),
//! and the chosen row's details (worked out when it is chosen).

use std::collections::{HashMap, HashSet};

use citrustool::front::text::count;
use citrustool_audio::csar::{self, Archive, FileData, SoundKind};
use citrustool_audio::cwar;
use citrustool_audio::project::{AudioItem, Holder};
use citrustool_audio::score::{self, Listing};

/// Bytes of a wave's start the Sounds tab shows.
pub const WAVE_HEAD: usize = 32;
/// Rows of "Uses the same wave" shown; the rest are counted.
pub const SAME_SHOWN: usize = 50;

/// A kind of row in the tree, in the tree's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TreeKind {
    Streams,
    Waves,
    Sequences,
    Banks,
    WaveArchives,
    Groups,
    Players,
}

impl TreeKind {
    pub const ALL: [TreeKind; 7] = [
        TreeKind::Streams,
        TreeKind::Waves,
        TreeKind::Sequences,
        TreeKind::Banks,
        TreeKind::WaveArchives,
        TreeKind::Groups,
        TreeKind::Players,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TreeKind::Streams => "Streams",
            TreeKind::Waves => "Waves",
            TreeKind::Sequences => "Sequences",
            TreeKind::Banks => "Banks",
            TreeKind::WaveArchives => "Wave archives",
            TreeKind::Groups => "Groups",
            TreeKind::Players => "Players",
        }
    }
}

/// What a row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Sound(usize),
    Bank(usize),
    WaveArchive(usize),
    /// A wave of a wave archive of the sound archive: (archive, index).
    Wave(usize, usize),
    Group(usize),
    Player(usize),
    /// A wave of a wave archive file (BCWAR).
    OwnWave(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub kind: TreeKind,
    pub name: String,
    pub source: Source,
    /// Rows right after this one that sit under it (a wave archive's waves).
    pub children: usize,
    /// True for a row under another.
    pub child: bool,
    lower: String,
}

/// A line of the tree as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeLine {
    /// A kind's heading with its count (of the rows that match the filter).
    Kind(TreeKind, usize),
    Row(usize),
}

/// A chosen row's details.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub facts: Vec<(&'static str, String)>,
    /// The groups holding it: (name, "embedded" or "link").
    pub groups: Vec<(String, &'static str)>,
    /// The archive goes on in loose group files that are not there: one may hold it too.
    pub more_groups: bool,
    /// The heading over `same` and the sounds there: (name, volume).
    pub same_title: &'static str,
    pub same: Vec<(String, String)>,
    /// What `same` leaves out.
    pub same_more: usize,
    /// A line for an empty `same`.
    pub same_none: Option<&'static str>,
    /// The wave it plays: its caption ("CWAV, SE_A #3") and first bytes.
    pub wave: Option<(String, Vec<u8>)>,
    /// The item (wave) that Play, Replace the wave and Save as WAV act on.
    pub item: Option<usize>,
    pub note: Option<&'static str>,
    /// What a sequence plays, or a bank's instruments: its heading and the listing.
    pub listing: Option<(&'static str, Result<Listing, String>)>,
}

/// A wave's size and first bytes.
type WaveBytes = (usize, Vec<u8>);

pub struct SoundTree {
    holder: Holder,
    archive: Option<Archive>,
    /// Each wave archive's label (as its waves are named) and size.
    labels: Vec<String>,
    /// None: its file is not in the archive.
    archive_sizes: Vec<Option<usize>>,
    /// The waves each sound plays (a wave sound: one per note), as `used_by` counts them.
    sound_wave: Vec<Vec<(usize, usize)>>,
    /// The wave sounds that play each wave.
    users: HashMap<(usize, usize), Vec<usize>>,
    waves: HashMap<(usize, usize), WaveBytes>,
    item_of: HashMap<(usize, usize), usize>,
    /// The sequences and the banks, by file.
    scores: HashMap<u32, Vec<u8>>,
    pub rows: Vec<TreeRow>,
    /// Rows per kind (rows under others not counted).
    pub counts: Vec<(TreeKind, usize)>,
    pub chosen: Option<usize>,
    /// The tree's own filter (the simple view's list keeps its own).
    pub filter: String,
    folded: HashSet<TreeKind>,
    open_archives: HashSet<usize>,
    lines: Option<(String, Vec<TreeLine>)>,
    /// The rows among `lines`.
    shown_rows: usize,
    detail: Option<(usize, Detail)>,
    /// How often the lines were worked out.
    pub builds: usize,
    /// The chosen row takes the keyboard focus when next drawn.
    pub focus_chosen: bool,
    /// The tree's scroll offset and visible height last drawn, to scroll a row chosen by key
    /// into view.
    pub view: (f32, f32),
}

/// "14,336".
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1,234 B".
fn bytes_text(n: usize) -> String {
    format!("{} B", grouped(n))
}

fn row(kind: TreeKind, name: String, source: Source) -> TreeRow {
    TreeRow {
        kind,
        lower: name.to_lowercase(),
        name,
        source,
        children: 0,
        child: false,
    }
}

/// The tree of a sound archive or a wave archive at `bytes`, whose items are `items`; `None`
/// for other files or one that does not read.
pub fn sound_tree(holder: Holder, bytes: &[u8], items: &[AudioItem]) -> Option<SoundTree> {
    let item_of: HashMap<(usize, usize), usize> = items
        .iter()
        .enumerate()
        .filter_map(|(n, i)| i.wave.map(|w| (w, n)))
        .collect();
    let mut tree = SoundTree {
        holder,
        archive: None,
        labels: Vec::new(),
        archive_sizes: Vec::new(),
        sound_wave: Vec::new(),
        users: HashMap::new(),
        waves: HashMap::new(),
        item_of,
        scores: HashMap::new(),
        rows: Vec::new(),
        counts: Vec::new(),
        chosen: None,
        filter: String::new(),
        folded: HashSet::new(),
        open_archives: HashSet::new(),
        lines: None,
        shown_rows: 0,
        detail: None,
        builds: 0,
        focus_chosen: false,
        view: (0.0, 0.0),
    };
    match holder {
        Holder::WaveArchive => {
            for (i, &(at, size)) in cwar::waves(bytes).ok()?.iter().enumerate() {
                tree.waves.insert((0, i), head_of(bytes, at, size));
                // a wave without an item keeps its row, named by its index
                let name = tree
                    .item_of
                    .get(&(0, i))
                    .and_then(|&it| items.get(it))
                    .map_or_else(|| format!("{i:03}"), |it| it.name.clone());
                tree.rows
                    .push(row(TreeKind::Waves, name, Source::OwnWave(i)));
            }
        }
        Holder::Archive => archive_rows(&mut tree, bytes, items)?,
        _ => return None,
    }
    tree.counts = TreeKind::ALL
        .iter()
        .map(|&k| {
            let n = tree.rows.iter().filter(|r| r.kind == k && !r.child).count();
            (k, n)
        })
        .filter(|&(_, n)| n > 0)
        .collect();
    Some(tree)
}

fn head_of(bytes: &[u8], at: usize, size: usize) -> WaveBytes {
    let end = at.saturating_add(size.min(WAVE_HEAD)).min(bytes.len());
    (
        size,
        bytes.get(at.min(end)..end).unwrap_or_default().to_vec(),
    )
}

fn named(name: &Option<String>, what: &str, n: usize) -> String {
    name.clone().unwrap_or_else(|| format!("{what} {n}"))
}

fn archive_rows(tree: &mut SoundTree, bytes: &[u8], items: &[AudioItem]) -> Option<()> {
    let a = csar::read(bytes).ok()?;
    let mut counts = Vec::new();
    for (i, w) in a.wave_archives.iter().enumerate() {
        let file = a.file(bytes, w.file);
        tree.archive_sizes.push(file.map(<[u8]>::len));
        let file = file.unwrap_or_default();
        let list = cwar::waves(file).unwrap_or_default();
        counts.push(list.len());
        for (n, &(at, size)) in list.iter().enumerate() {
            tree.waves.insert((i, n), head_of(file, at, size));
        }
        // the label the items carry ("SE_A/003"), else the archive's own name
        let label = (0..list.len())
            .find_map(|n| tree.item_of.get(&(i, n)))
            .and_then(|&it| items.get(it))
            .and_then(|it| it.name.rsplit_once('/').map(|(l, _)| l.to_string()))
            .or_else(|| w.name.clone())
            .unwrap_or_else(|| format!("WARC_{i}"));
        tree.labels.push(label);
    }
    let sequences = a.sounds.iter().filter(|s| s.kind == SoundKind::Sequence);
    // files lie side by side: only a made-up archive leads to more bytes than it has
    let mut room = bytes.len();
    for file in sequences
        .map(|s| s.file)
        .chain(a.banks.iter().map(|b| b.file))
    {
        if !tree.scores.contains_key(&file)
            && let Some(own) = a.file(bytes, file)
            && let Some(left) = room.checked_sub(own.len())
        {
            room = left;
            tree.scores.insert(file, own.to_vec());
        }
    }
    // each CWSD read once, however many sounds it holds
    tree.sound_wave = a
        .all_sound_waves(bytes)
        .into_iter()
        .map(|mut waves| {
            let mut seen = std::collections::HashSet::new();
            waves.retain(|w| seen.insert(*w));
            waves
        })
        .collect();
    for (n, waves) in tree.sound_wave.iter().enumerate() {
        for w in waves {
            tree.users.entry(*w).or_default().push(n);
        }
    }
    for (kind, of) in [
        (TreeKind::Streams, SoundKind::Stream),
        (TreeKind::Waves, SoundKind::Wave),
        (TreeKind::Sequences, SoundKind::Sequence),
    ] {
        for (n, s) in a.sounds.iter().enumerate().filter(|(_, s)| s.kind == of) {
            tree.rows
                .push(row(kind, named(&s.name, "sound", n), Source::Sound(n)));
        }
    }
    for (n, b) in a.banks.iter().enumerate() {
        tree.rows.push(row(
            TreeKind::Banks,
            named(&b.name, "bank", n),
            Source::Bank(n),
        ));
    }
    let beyond = a.outside() > 0;
    for (i, &waves) in counts.iter().enumerate() {
        let holds = match tree.archive_sizes[i] {
            None if beyond => "in a loose group file that is not there".to_string(),
            _ => count(waves, "wave", "waves"),
        };
        let name = format!("{}, {holds}", tree.labels[i]);
        let mut parent = row(TreeKind::WaveArchives, name, Source::WaveArchive(i));
        parent.children = waves;
        tree.rows.push(parent);
        for n in 0..waves {
            let name = tree
                .item_of
                .get(&(i, n))
                .and_then(|&it| items.get(it))
                .map_or_else(
                    || format!("{}/{n:03}", tree.labels[i]),
                    |it| it.name.clone(),
                );
            let mut r = row(TreeKind::WaveArchives, name, Source::Wave(i, n));
            r.child = true;
            tree.rows.push(r);
        }
    }
    for (n, g) in a.groups.iter().enumerate() {
        let items = g.embedded_count() + g.linked_count();
        let name = format!(
            "{}, {}",
            named(&g.name, "group", n),
            count(items, "item", "items")
        );
        tree.rows
            .push(row(TreeKind::Groups, name, Source::Group(n)));
    }
    for (n, p) in a.players.iter().enumerate() {
        tree.rows.push(row(
            TreeKind::Players,
            named(&p.name, "player", n),
            Source::Player(n),
        ));
    }
    tree.archive = Some(a);
    Some(())
}

impl SoundTree {
    pub fn holder(&self) -> Holder {
        self.holder
    }

    /// The lines shown for `filter`, worked out again only when the filter or a fold changed.
    pub fn lines(&mut self, filter: &str) -> &[TreeLine] {
        self.refresh(filter);
        self.shown()
    }

    /// Works the lines out for `filter` when it or a fold changed.
    pub fn refresh(&mut self, filter: &str) {
        let needle = filter.trim().to_lowercase();
        if self.lines.as_ref().is_none_or(|(f, _)| *f != needle) {
            let lines = self.work_out(&needle);
            self.shown_rows = lines
                .iter()
                .filter(|l| matches!(l, TreeLine::Row(_)))
                .count();
            self.builds += 1;
            self.lines = Some((needle, lines));
        }
    }

    /// How many rows the lines last worked out show.
    pub fn shown_rows(&self) -> usize {
        self.shown_rows
    }

    /// The lines last worked out.
    pub fn shown(&self) -> &[TreeLine] {
        self.lines.as_ref().map_or(&[], |(_, l)| l.as_slice())
    }

    fn work_out(&self, needle: &str) -> Vec<TreeLine> {
        let mut out = Vec::new();
        for kind in TreeKind::ALL {
            let at = out.len();
            let mut n = 0;
            let mut i = 0;
            while i < self.rows.len() {
                let r = &self.rows[i];
                if r.kind != kind {
                    i += 1;
                    continue;
                }
                if !needle.is_empty() {
                    // a filter shows every row that matches, folded or not
                    if r.lower.contains(needle) {
                        out.push(TreeLine::Row(i));
                        n += 1;
                    }
                    i += 1;
                    continue;
                }
                n += usize::from(!r.child);
                let open = self.open_archives.contains(&i);
                if !self.folded.contains(&kind) {
                    out.push(TreeLine::Row(i));
                    if open {
                        out.extend((i + 1..=i + r.children).map(TreeLine::Row));
                    }
                }
                i += 1 + r.children;
            }
            if n > 0 {
                out.insert(at, TreeLine::Kind(kind, n));
            }
        }
        out
    }

    pub fn folded(&self, kind: TreeKind) -> bool {
        self.folded.contains(&kind)
    }

    pub fn fold(&mut self, kind: TreeKind) {
        if !self.folded.remove(&kind) {
            self.folded.insert(kind);
        }
        self.lines = None;
    }

    pub fn is_open(&self, row: usize) -> bool {
        self.open_archives.contains(&row)
    }

    /// Opens or closes the wave archive at `row` on its waves.
    pub fn set_open(&mut self, row: usize, open: bool) {
        if self.rows.get(row).is_some_and(|r| r.children > 0)
            && (if open {
                self.open_archives.insert(row)
            } else {
                self.open_archives.remove(&row)
            })
        {
            self.lines = None;
        }
    }

    /// The row `by` lines from the chosen one among the lines last worked out (the first row
    /// when none is chosen).
    pub fn step(&self, by: isize) -> Option<usize> {
        let rows: Vec<usize> = self
            .lines
            .as_ref()?
            .1
            .iter()
            .filter_map(|l| match l {
                TreeLine::Row(r) => Some(*r),
                TreeLine::Kind(..) => None,
            })
            .collect();
        let at = self.chosen.and_then(|c| rows.iter().position(|&r| r == c));
        let next = match at {
            None => 0,
            Some(at) => (at as isize + by).clamp(0, rows.len() as isize - 1) as usize,
        };
        rows.get(next).copied()
    }

    /// Where row `row` is among the lines last worked out.
    pub fn line_of(&self, row: usize) -> Option<usize> {
        self.lines
            .as_ref()?
            .1
            .iter()
            .position(|l| *l == TreeLine::Row(row))
    }

    /// The chosen row's details, worked out once per choice.
    pub fn detail(&mut self, items: &[AudioItem]) -> Option<&Detail> {
        let chosen = self.chosen?;
        if self.detail.as_ref().is_none_or(|(c, _)| *c != chosen) {
            let d = self.work_out_detail(chosen, items)?;
            self.detail = Some((chosen, d));
        }
        self.detail.as_ref().map(|(_, d)| d)
    }

    /// Keeps the choice and the folds of `old`, the tree of this file before it was read again
    /// (when its rows are still the same).
    pub fn keep_from(&mut self, old: &SoundTree) {
        if old.rows.len() == self.rows.len() {
            self.chosen = old.chosen;
            self.filter = old.filter.clone();
            self.folded = old.folded.clone();
            self.open_archives = old.open_archives.clone();
        }
    }

    fn groups_of(&self, file: u32) -> Vec<(String, &'static str)> {
        let Some(a) = &self.archive else {
            return Vec::new();
        };
        a.groups
            .iter()
            .enumerate()
            .filter_map(|(n, g)| {
                let load = if g.embeds(file) {
                    "embedded"
                } else if g.links(file) {
                    "link"
                } else {
                    return None;
                };
                Some((named(&g.name, "group", n), load))
            })
            .collect()
    }

    /// The facts and the bytes of wave `w`, its item and the groups of its wave archive.
    /// "CWAV, SE_A #3".
    fn caption(&self, w: (usize, usize)) -> String {
        match self.holder {
            Holder::WaveArchive => format!("CWAV, #{}", w.1),
            _ => format!(
                "CWAV, {} #{}",
                self.labels.get(w.0).map_or("?", String::as_str),
                w.1
            ),
        }
    }

    fn wave_part(&self, w: (usize, usize), items: &[AudioItem], d: &mut Detail) {
        let caption = self.caption(w);
        d.facts.push(("Wave", caption.clone()));
        d.item = self.item_of.get(&w).copied();
        if let Some(item) = d.item.and_then(|i| items.get(i)) {
            d.facts.push(("Audio", item.facts_list()));
        }
        if let Some((size, head)) = self.waves.get(&w) {
            d.facts.push(("Size", bytes_text(*size)));
            d.wave = Some((caption, head.clone()));
        }
        if let Some(a) = &self.archive
            && let Some(warc) = a.wave_archives.get(w.0)
        {
            d.groups = self.groups_of(warc.file);
        }
    }

    /// The wave sounds that play any of `waves`, each once, but `not`.
    fn users_of(&self, waves: &[(usize, usize)], not: Option<usize>, d: &mut Detail) {
        let Some(a) = &self.archive else {
            return;
        };
        let mut list: Vec<usize> = Vec::new();
        for w in waves {
            for &n in self.users.get(w).into_iter().flatten() {
                if Some(n) != not && !list.contains(&n) {
                    list.push(n);
                }
            }
        }
        d.same_more = list.len().saturating_sub(SAME_SHOWN);
        d.same = list
            .iter()
            .take(SAME_SHOWN)
            .map(|&n| {
                let s = &a.sounds[n];
                (
                    named(&s.name, "sound", n),
                    s.volume.map_or("unknown".into(), |v| v.to_string()),
                )
            })
            .collect();
    }

    fn work_out_detail(&self, chosen: usize, items: &[AudioItem]) -> Option<Detail> {
        let source = self.rows.get(chosen)?.source;
        let mut d = Detail::default();
        let id = |kind: u32, n: usize| format!("0x{:08X}", (kind << 24) | n as u32);
        if let Source::OwnWave(i) = source {
            d.facts.push(("Kind", "wave".into()));
            self.wave_part((0, i), items, &mut d);
            return Some(d);
        }
        let a = self.archive.as_ref()?;
        d.more_groups = a.outside() > 0;
        match source {
            Source::Sound(n) => {
                let s = a.sounds.get(n)?;
                d.facts.push(("ID", id(1, n)));
                d.facts.push((
                    "Kind",
                    match s.kind {
                        SoundKind::Stream => "stream sound",
                        SoundKind::Wave => "wave sound",
                        SoundKind::Sequence => "sequence sound",
                    }
                    .into(),
                ));
                let player =
                    a.players
                        .get((s.player & 0x00FF_FFFF) as usize)
                        .map_or("none".into(), |p| {
                            format!(
                                "{}, {}",
                                named(&p.name, "player", (s.player & 0x00FF_FFFF) as usize),
                                p.voices.map_or("voices unknown".into(), |v| {
                                    count(v as usize, "voice", "voices")
                                })
                            )
                        });
                d.facts.push(("Player", player));
                let or_unset = |v: Option<u8>| v.map_or("not set".into(), |v| v.to_string());
                d.facts.push(("Priority", or_unset(s.priority)));
                d.facts.push((
                    "Volume",
                    s.volume.map_or("unknown".into(), |v| format!("{v} / 127")),
                ));
                d.facts.push(("Pan", pan_words(s.pan)));
                d.facts.push(("Actor player", or_unset(s.actor)));
                match s.kind {
                    SoundKind::Wave => {
                        d.same_title = "Uses the same wave";
                        d.same_none = Some("No other sound plays this wave.");
                        let waves = self.sound_wave.get(n).cloned().unwrap_or_default();
                        match waves.first() {
                            Some(&w) => {
                                // Play, Replace and the bytes act on its first wave
                                self.wave_part(w, items, &mut d);
                                for &other in &waves[1..] {
                                    d.facts.push(("Also plays", self.caption(other)));
                                    if let Some(warc) = a.wave_archives.get(other.0) {
                                        d.groups =
                                            merge_groups(&d.groups, &self.groups_of(warc.file));
                                    }
                                }
                                self.users_of(&waves, Some(n), &mut d);
                            }
                            None => {
                                d.facts.push(("Wave", "not found".into()));
                                d.note = Some(
                                    "The wave of this sound cannot be read, so it cannot be played or replaced here.",
                                );
                            }
                        }
                        // the groups holding the sound's CWSD and those holding its wave
                        d.groups = merge_groups(&d.groups, &self.groups_of(s.file));
                    }
                    SoundKind::Stream => {
                        let path = match a.files.get(s.file as usize).map(|f| &f.data) {
                            Some(FileData::External(p)) => p.clone(),
                            _ => "not named".into(),
                        };
                        d.facts.push(("Stream", path));
                        d.groups = self.groups_of(s.file);
                        d.note =
                            Some("The stream is a file of its own: open it to play or replace it.");
                    }
                    SoundKind::Sequence => {
                        let banks: Vec<String> = s
                            .banks
                            .iter()
                            .map(|&b| {
                                let b = (b & 0x00FF_FFFF) as usize;
                                a.banks.get(b).map_or_else(
                                    || format!("bank {b}"),
                                    |x| named(&x.name, "bank", b),
                                )
                            })
                            .collect();
                        d.facts.push(("Banks", list_or_none(&banks)));
                        d.groups = self.groups_of(s.file);
                        d.note = Some("A sequence plays notes with the instruments of its banks.");
                        d.listing = Some((
                            "What it plays",
                            self.score(a, s.file)
                                .and_then(|b| score::sequence(b, s.start.unwrap_or(0)))
                                .map_err(|e| e.to_string()),
                        ));
                    }
                }
            }
            Source::Bank(n) => {
                let b = a.banks.get(n)?;
                d.facts.push(("ID", id(3, n)));
                d.facts.push(("Kind", "bank".into()));
                let warcs: Vec<String> = b
                    .wave_archives
                    .iter()
                    .map(|&w| {
                        let w = (w & 0x00FF_FFFF) as usize;
                        self.labels
                            .get(w)
                            .cloned()
                            .unwrap_or_else(|| format!("WARC {w}"))
                    })
                    .collect();
                d.facts.push(("Wave archives", list_or_none(&warcs)));
                let players: Vec<String> = a
                    .sounds
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.banks.iter().any(|&x| (x & 0x00FF_FFFF) as usize == n))
                    .map(|(i, s)| named(&s.name, "sound", i))
                    .collect();
                d.facts.push(("Played by", list_or_none(&players)));
                d.groups = self.groups_of(b.file);
                let names = self
                    .item_of
                    .iter()
                    .filter_map(|(&at, &i)| Some((at, items.get(i)?.name.clone())))
                    .collect();
                d.listing = Some((
                    "Instruments",
                    self.score(a, b.file)
                        .and_then(|b| score::instruments(b, &names))
                        .map_err(|e| e.to_string()),
                ));
            }
            Source::WaveArchive(n) => {
                let w = a.wave_archives.get(n)?;
                d.facts.push(("ID", id(5, n)));
                d.facts.push(("Kind", "wave archive".into()));
                match self.archive_sizes.get(n).copied().flatten() {
                    None if self.outside() > 0 => {
                        d.facts.push(("Waves", score::missing(a).to_string()));
                    }
                    size => {
                        let waves = self.rows.get(chosen).map_or(0, |r| r.children);
                        d.facts.push(("Waves", grouped(waves)));
                        d.facts.push(("Size", bytes_text(size.unwrap_or(0))));
                    }
                }
                d.groups = self.groups_of(w.file);
            }
            Source::Wave(i, n) => {
                d.facts.push(("Kind", "wave".into()));
                self.wave_part((i, n), items, &mut d);
                d.same_title = "Sounds that play it";
                d.same_none = Some("No sound plays this wave.");
                self.users_of(&[(i, n)], None, &mut d);
                if let Some(item) = d.item.and_then(|i| items.get(i))
                    && !item.used_by.is_empty()
                {
                    d.facts.push(("Used by", item.used_by.join(", ")));
                }
            }
            Source::Group(n) => {
                let g = a.groups.get(n)?;
                d.facts.push(("ID", id(6, n)));
                d.facts.push(("Kind", "group".into()));
                d.facts
                    .push(("Embeds", count(g.embedded_count(), "file", "files")));
                d.facts
                    .push(("Links", count(g.linked_count(), "file", "files")));
            }
            Source::Player(n) => {
                let p = a.players.get(n)?;
                d.facts.push(("ID", id(4, n)));
                d.facts.push(("Kind", "player".into()));
                d.facts.push((
                    "Voices",
                    p.voices.map_or("unknown".into(), |v| v.to_string()),
                ));
                let sounds = a
                    .sounds
                    .iter()
                    .filter(|s| (s.player & 0x00FF_FFFF) as usize == n)
                    .count();
                d.facts.push(("Sounds", grouped(sounds)));
            }
            Source::OwnWave(_) => {}
        }
        Some(d)
    }

    /// The bytes of the sequence or bank `file`.
    fn score(&self, a: &Archive, file: u32) -> Result<&[u8], citrustool_audio::AudioError> {
        self.scores
            .get(&file)
            .filter(|b| !b.is_empty())
            .map(Vec::as_slice)
            .ok_or_else(|| score::missing(a))
    }

    /// How many sequence sounds the archive has whose sequence is there.
    pub fn sequences(&self) -> usize {
        let sounds = self.archive.as_ref().map_or(&[][..], |a| &a.sounds);
        let there = |file| self.scores.get(&file).is_some_and(|b| !b.is_empty());
        sounds
            .iter()
            .filter(|s| s.kind == SoundKind::Sequence && there(s.file))
            .count()
    }

    /// How many of the archive's files lie past its end.
    pub fn outside(&self) -> usize {
        self.archive.as_ref().map_or(0, Archive::outside)
    }

    /// Whether none of the loose group files of the archive is there: then it is only read.
    pub fn cut(&self) -> bool {
        self.archive.as_ref().is_some_and(Archive::cut)
    }

    /// What the File tab says section `name` holds.
    pub fn holds(&self, name: &str) -> Option<String> {
        match (&self.archive, name) {
            (Some(_), "STRG") => Some("names".into()),
            (Some(_), "INFO") => Some("sounds, banks, players, groups".into()),
            (Some(a), "FILE") => Some(format!(
                "{}, {}",
                count(a.wave_archives.len(), "wave archive", "wave archives"),
                count(a.banks.len(), "bank", "banks")
            )),
            (None, "INFO") => Some("the wave table".into()),
            (None, "FILE") => Some(count(self.rows.len(), "wave", "waves")),
            _ => None,
        }
    }

    /// The counts the File tab shows: (what, how many).
    pub fn file_counts(&self) -> Vec<(&'static str, usize)> {
        let Some(a) = &self.archive else {
            return vec![("Waves", self.rows.len())];
        };
        let sounds = |k| a.sounds.iter().filter(|s| s.kind == k).count();
        vec![
            ("Sounds", a.sounds.len()),
            ("Stream sounds", sounds(SoundKind::Stream)),
            ("Wave sounds", sounds(SoundKind::Wave)),
            ("Sequence sounds", sounds(SoundKind::Sequence)),
            ("Banks", a.banks.len()),
            ("Wave archives", a.wave_archives.len()),
            ("Groups", a.groups.len()),
            ("Players", a.players.len()),
        ]
    }
}

/// The groups of `a` and of `b`, each once, in order; a group that embeds it in either holds
/// it embedded.
pub fn merge_groups(
    a: &[(String, &'static str)],
    b: &[(String, &'static str)],
) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    for (name, load) in a.iter().chain(b) {
        match out.iter_mut().find(|(n, _)| n == name) {
            Some(seen) if *load == "embedded" => seen.1 = "embedded",
            Some(_) => {}
            None => out.push((name.clone(), load)),
        }
    }
    out
}

fn list_or_none(list: &[String]) -> String {
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

/// How a sound takes its place between left and right.
fn pan_words([mode, curve]: [u8; 2]) -> String {
    let sides = match mode {
        0 => "both sides of a stereo wave move",
        1 => "as a balance",
        n => return format!("mode {n}, curve {curve}"),
    };
    let middle = match curve {
        0 | 3 => "-3 dB",
        6 => "-6 dB",
        1 | 2 | 4 | 5 | 7 | 8 => "0 dB",
        n => return format!("{sides}, curve {n}"),
    };
    format!("{sides}, the middle at {middle}")
}

#[cfg(test)]
mod tests {
    use super::{Source, merge_groups, pan_words, sound_tree};
    use citrustool_audio::project::Holder;
    use citrustool_audio::testing::{ArchiveSpec, csar_bytes, cwar_bytes};

    fn archive() -> Vec<u8> {
        let w = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[citrustool_audio::testing::tone(300, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        let warc = cwar_bytes(&[w.clone(), w]);
        csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc.clone(), warc.clone(), warc],
            extra_sounds: 0,
        })
    }

    #[test]
    fn pans_are_said_in_words() {
        assert_eq!(
            pan_words([0, 1]),
            "both sides of a stereo wave move, the middle at 0 dB"
        );
        assert_eq!(pan_words([1, 6]), "as a balance, the middle at -6 dB");
        assert_eq!(pan_words([1, 9]), "as a balance, curve 9");
        assert_eq!(pan_words([2, 0]), "mode 2, curve 0");
    }

    #[test]
    fn a_wave_sound_whose_wave_does_not_read_offers_no_replace() {
        let mut b = archive();
        // SE_WAVE's entry: file 2, player 0, volume 96; its wave sound index 0x24 further on
        let at = b
            .windows(9)
            .position(|w| w == [2, 0, 0, 0, 0, 0, 0, 4, 96])
            .unwrap();
        b[at + 0x24..at + 0x28].copy_from_slice(&7u32.to_le_bytes());
        let mut t = sound_tree(Holder::Archive, &b, &[]).unwrap();
        t.chosen = t.rows.iter().position(|r| r.source == Source::Sound(1));
        let d = t.detail(&[]).unwrap();
        assert_eq!(d.item, None);
        assert!(d.facts.contains(&("Wave", "not found".into())));
        assert!(d.note.unwrap().contains("cannot be played or replaced"));
    }

    #[test]
    fn a_sequence_and_a_bank_list_what_they_hold() {
        let b = archive();
        let mut t = sound_tree(Holder::Archive, &b, &[]).unwrap();
        t.chosen = t.rows.iter().position(|r| r.source == Source::Sound(0));
        let (title, listing) = t.detail(&[]).unwrap().listing.clone().unwrap();
        assert_eq!(title, "What it plays");
        assert!(
            listing
                .unwrap()
                .lines
                .contains(&"  0003  tempo 120 BPM".to_string())
        );
        t.chosen = t.rows.iter().position(|r| r.source == Source::Bank(0));
        let (title, listing) = t.detail(&[]).unwrap().listing.clone().unwrap();
        assert_eq!(title, "Instruments");
        assert_eq!(listing.unwrap().lines[0], "Program 0:");
        // a wave sound has none
        t.chosen = t.rows.iter().position(|r| r.source == Source::Sound(1));
        assert!(t.detail(&[]).unwrap().listing.is_none());
    }

    #[test]
    fn a_wave_archive_of_a_missing_group_is_not_called_empty() {
        let mut b = archive();
        let third = b
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"CWAR")
            .nth(2)
            .unwrap()
            .0;
        b.truncate(third);
        let mut t = sound_tree(Holder::Archive, &b, &[]).unwrap();
        assert!(t.outside() > 0 && t.cut());
        let of = |s| t.rows.iter().position(|r| r.source == s).unwrap();
        let (here, past) = (of(Source::WaveArchive(0)), of(Source::WaveArchive(2)));
        assert!(t.rows[here].name.ends_with(", 2 waves"));
        assert!(
            t.rows[past]
                .name
                .ends_with(", in a loose group file that is not there")
        );
        t.chosen = Some(past);
        let d = t.detail(&[]).unwrap();
        assert!(d.more_groups);
        let waves = &d.facts.iter().find(|f| f.0 == "Waves").unwrap().1;
        assert!(waves.contains("not there"), "{waves}");
        assert!(d.facts.iter().all(|f| f.0 != "Size"));
    }

    #[test]
    fn an_archive_that_leads_to_one_sequence_over_and_over_copies_it_once() {
        let stream = [0xFB; 5000];
        let sequence = citrustool_audio::testing::cseq_bytes(&stream, &[]);
        let b = citrustool_audio::testing::crafted_archive(1000, 1000, &sequence);
        let t = sound_tree(Holder::Archive, &b, &[]).unwrap();
        assert_eq!(t.rows.len(), 1000);
        let copied: usize = t.scores.values().map(Vec::len).sum();
        assert!((1..=b.len()).contains(&copied), "{copied} of {}", b.len());
    }

    #[test]
    fn a_sound_counts_for_every_wave_it_plays() {
        let b = archive();
        let mut t = sound_tree(Holder::Archive, &b, &[]).unwrap();
        // wave 0 of wave archive 1: SE_WAVE, SE_WAVE_LOUD and, by its second note, SE_WAVE_B
        t.chosen = t.rows.iter().position(|r| r.source == Source::Wave(1, 0));
        let users: Vec<String> = t
            .detail(&[])
            .unwrap()
            .same
            .iter()
            .map(|s| s.0.clone())
            .collect();
        assert_eq!(users, ["SE_WAVE", "SE_WAVE_LOUD", "SE_WAVE_B"]);
        // as the library's used_by says
        let a = citrustool_audio::csar::read(&b).unwrap();
        let w = &a.waves(&b).unwrap()[2];
        assert_eq!(w.used_by, users);
    }

    #[test]
    fn a_wave_archive_wave_without_an_item_keeps_its_row() {
        let w = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[citrustool_audio::testing::tone(300, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        let t = sound_tree(Holder::WaveArchive, &cwar_bytes(&[w.clone(), w]), &[]).unwrap();
        let names: Vec<&str> = t.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["000", "001"]);
    }

    #[test]
    fn groups_merge_once_and_embedded_wins() {
        let a = [("G1".to_string(), "link"), ("G2".to_string(), "embedded")];
        let b = [("G1".to_string(), "embedded"), ("G3".to_string(), "link")];
        assert_eq!(
            merge_groups(&a, &b),
            [
                ("G1".to_string(), "embedded"),
                ("G2".to_string(), "embedded"),
                ("G3".to_string(), "link")
            ]
        );
    }
}
