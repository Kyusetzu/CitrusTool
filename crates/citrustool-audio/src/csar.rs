//! BCSAR: the sound archive. STRG names the items; INFO lists sounds, banks, wave archives,
//! groups and files (internal ones point into the FILE block, external ones name a stream's path);
//! FILE holds the archive's files. Groups (CGRP) embed files too, and in ACNL file entries point
//! into those groups' bytes. Replacing a file rebuilds every group that embeds it, the FILE block,
//! and every offset and size; all other files keep their bytes. An archive cut on purpose goes on in
//! loose group files ([`crate::loose`]).

use std::collections::HashMap;

use crate::AudioError;
use crate::bin::Reader;

const WHAT: &str = "BCSAR";

/// An item ID's index (the high byte says the kind).
pub(crate) fn index(id: u32) -> usize {
    (id & 0x00FF_FFFF) as usize
}

/// What a sound plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    Stream,
    Wave,
    Sequence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    pub name: Option<String>,
    pub kind: SoundKind,
    pub file: u32,
    /// The banks a sequence plays with.
    pub banks: Vec<u32>,
    /// Where a sequence sound starts in its sequence's stream.
    pub start: Option<u32>,
    /// The player's ID (`u32::MAX` when it does not read).
    pub player: u32,
    /// Of 127.
    pub volume: Option<u8>,
    /// The player priority and the actor player, when the sound's flags carry them.
    pub priority: Option<u8>,
    pub actor: Option<u8>,
    /// How much a sequence's voices count for when they run short (tracks add their own), and
    /// whether (not 0) they still do once let go.
    pub voice: [u8; 2],
    /// How a stereo wave takes its place, and the curve that goes by.
    pub pan: [u8; 2],
    /// A wave sound's place among its CWSD's wave sounds.
    pub wave_index: Option<u32>,
}

/// A player: how many sounds it plays at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub name: Option<String>,
    /// `None` when the entry does not read.
    pub voices: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    pub name: Option<String>,
    pub file: u32,
    pub wave_archives: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveArchive {
    pub name: Option<String>,
    pub file: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileData {
    /// In the FILE block: (offset in the archive, size), or `None` when only groups hold it.
    Internal(Option<(usize, usize)>),
    /// A path outside the archive (a stream).
    External(String),
    /// In a loose group file that is not there: (offset in the whole archive, size). Past the end
    /// of an archive cut on purpose, or in the empty place of a group ([`crate::loose`]).
    Outside(usize, usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub data: FileData,
    /// Where the entry's (offset, size) lie, for internal files.
    record: Option<usize>,
}

/// A file embedded in a group: its ID, (offset in the archive, size), and where that is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Embedded {
    file: u32,
    at: usize,
    size: usize,
    record: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: Option<String>,
    pub file: u32,
    embedded: Vec<Embedded>,
    /// The files the group lists without a copy of them.
    linked: Vec<u32>,
}

/// A wave in one of the archive's wave archives, named for what plays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveRef {
    /// Index of the wave archive.
    pub archive: usize,
    /// Index of the wave inside it.
    pub index: usize,
    /// "<user>/<index>", "<archive name>/<index>" or "WARC_<n>/<index>".
    pub name: String,
    /// The sounds and banks that play the wave archive.
    pub used_by: Vec<String>,
}

/// The archive's tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    pub version: u32,
    pub sounds: Vec<Sound>,
    pub banks: Vec<Bank>,
    pub wave_archives: Vec<WaveArchive>,
    pub groups: Vec<Group>,
    pub players: Vec<Player>,
    pub files: Vec<FileEntry>,
    /// (offset, size) of the FILE block, and where the header records its size.
    file_block: (usize, usize),
    file_record: usize,
    /// The FILE block comes after the header's table and every other block, so a rebuild can
    /// grow or shrink it in place.
    file_last: bool,
    /// The file ends before the size it states: its loose groups were not joined to it.
    cut: bool,
}

/// Whether a file at `at` is the empty place of a loose group that is not there: every kind of
/// file starts with its letters.
fn is_hole(b: &[u8], at: usize, size: usize) -> bool {
    let head = b.get(at..at.saturating_add(size.min(16)));
    size > 0 && head.is_some_and(|h| h.iter().all(|&v| v == 0))
}

/// The archive's tables.
pub fn read(b: &[u8]) -> Result<Archive, AudioError> {
    let r = Reader::new(WHAT, b);
    if r.get::<4>(0)? != *b"CSAR" || r.u16(4)? != 0xFEFF {
        return Err(r.bad("not a little-endian CSAR file"));
    }
    let mut blocks = HashMap::new();
    let table_len = 0x14 + 12 * usize::from(r.u16(0x10)?);
    for i in 0..usize::from(r.u16(0x10)?).min(8) {
        let at = 0x14 + 12 * i;
        // a block that is not there keeps its row, without a place
        if r.u32(at + 4)? != u32::MAX {
            blocks.insert(r.u16(at)?, (r.usize(at + 4)?, r.usize(at + 8)?, at));
        }
    }
    let (Some(&info), Some(&file)) = (blocks.get(&0x2001), blocks.get(&0x2002)) else {
        return Err(r.bad("missing its INFO or FILE block"));
    };
    // names; an archive can come without any
    let (table, count) = match blocks.get(&0x2000) {
        None => (0, 0),
        Some(strg) => {
            let sbase = strg.0 + 8;
            let (_, table) = r
                .reference(sbase, sbase)?
                .ok_or_else(|| r.bad("no string table"))?;
            (table, r.usize(table)?)
        }
    };
    if count > 1_000_000 {
        return Err(r.bad("an impossible string table"));
    }
    let mut strings = Vec::with_capacity(count.min(b.len() / 12));
    for i in 0..count {
        let e = table + 4 + 12 * i;
        let (at, size) = (table + r.usize(e + 4)?, r.usize(e + 8)?);
        let raw =
            r.b.get(at..at + size.saturating_sub(1))
                .ok_or_else(|| r.bad("a string past the end"))?;
        strings.push(String::from_utf8_lossy(raw).into_owned());
    }
    let name = |flags: u32, at: usize| -> Result<Option<String>, AudioError> {
        Ok(if flags & 1 != 0 {
            strings.get(r.usize(at)?).cloned()
        } else {
            None
        })
    };
    let base = info.0 + 8;
    let mut tables = HashMap::new();
    for i in 0..8 {
        if let Some((kind, at)) = r.reference(base + 8 * i, base)? {
            tables.insert(kind, at);
        }
    }
    let list = |kind: u16| -> Result<Vec<usize>, AudioError> {
        match tables.get(&kind) {
            Some(&t) => r.table_up_to(t, 1_000_000),
            None => Ok(Vec::new()),
        }
    };
    let ids = |at: usize| -> Result<Vec<u32>, AudioError> {
        let n = r.usize(at)?.min(4096);
        (0..n).map(|i| r.u32(at + 4 + 4 * i)).collect()
    };
    let mut sounds = Vec::new();
    for s in list(0x2100)? {
        let detail = r.reference(s + 0xC, s)?;
        let kind = match detail.map(|d| d.0) {
            Some(0x2201) => SoundKind::Stream,
            Some(0x2202) => SoundKind::Wave,
            Some(0x2203) => SoundKind::Sequence,
            _ => continue,
        };
        let banks = match (kind, detail) {
            (SoundKind::Sequence, Some((_, d))) => match r.reference(d, d)? {
                Some((_, t)) => ids(t)?,
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        let flags = r.u32(s + 0x14)?;
        // the flags' values follow in the order of their bits, one word each
        let value = |bit: u32| {
            (flags & (1 << bit) != 0)
                .then(|| s + 0x18 + 4 * (flags & ((1 << bit) - 1)).count_ones() as usize)
        };
        let priority = value(2).and_then(|at| r.get::<2>(at).ok());
        sounds.push(Sound {
            name: name(flags, s + 0x18)?,
            kind,
            file: r.u32(s)?,
            banks,
            start: match (kind, detail) {
                (SoundKind::Sequence, Some((_, d))) => r.u32(d + 16).ok(),
                _ => None,
            },
            player: r.u32(s + 4).unwrap_or(u32::MAX),
            volume: r.get::<1>(s + 8).ok().map(|v| v[0]),
            priority: priority.map(|p| p[0]),
            actor: priority.map(|p| p[1]),
            voice: match (kind, detail) {
                (SoundKind::Sequence, Some((_, d))) => r.get::<2>(d + 20).unwrap_or([64, 0]),
                _ => [64, 0],
            },
            pan: (value(1).and_then(|at| r.get::<2>(at).ok())).unwrap_or([0; 2]),
            // a wave sound's info starts with its index among the CWSD's wave sounds
            wave_index: match (kind, detail) {
                (SoundKind::Wave, Some((_, d))) => r.u32(d).ok(),
                _ => None,
            },
        });
    }
    let mut banks = Vec::new();
    for e in list(0x2101)? {
        banks.push(Bank {
            name: name(r.u32(e + 0xC)?, e + 0x10)?,
            file: r.u32(e)?,
            wave_archives: match r.reference(e + 4, e)? {
                Some((_, t)) => ids(t)?,
                None => Vec::new(),
            },
        });
    }
    let mut wave_archives = Vec::new();
    for e in list(0x2103)? {
        wave_archives.push(WaveArchive {
            name: name(r.u32(e + 8)?, e + 0xC)?,
            file: r.u32(e)?,
        });
    }
    // read only to be shown: a table that does not read leaves the list empty, an entry that
    // does not read keeps its place (sounds name players by index)
    let players = list(0x2102)
        .unwrap_or_default()
        .into_iter()
        .map(|e| Player {
            name: r
                .u32(e + 4)
                .ok()
                .and_then(|flags| name(flags, e + 8).ok().flatten()),
            voices: r.u32(e).ok(),
        })
        .collect();
    let payload = file.0 + 8;
    let stated = r.usize(0xC)?;
    let mut files = Vec::new();
    for e in list(0x2106)? {
        let Some((kind, at)) = r.reference(e, e)? else {
            files.push(FileEntry {
                data: FileData::Internal(None),
                record: None,
            });
            continue;
        };
        files.push(match kind {
            0x220C => {
                let (offset, size) = (r.u32(at + 4)?, r.usize(at + 8)?);
                let data = (offset != u32::MAX).then_some((payload + offset as usize, size));
                let end = match data {
                    Some((o, s)) => o.checked_add(s).ok_or_else(|| r.bad("a huge file"))?,
                    None => 0,
                };
                // an archive cut on purpose states its full size and ends between two files
                let cut = data.is_some_and(|(o, _)| o >= b.len()) && end <= stated;
                if end > b.len() && !cut {
                    return Err(r.bad("a file past the end"));
                }
                FileEntry {
                    data: match data {
                        Some((o, s)) if end > b.len() || is_hole(b, o, s) => {
                            FileData::Outside(o, s)
                        }
                        _ => FileData::Internal(data),
                    },
                    record: Some(at + 4),
                }
            }
            0x220D => {
                let tail = r.b.get(at..).ok_or_else(|| r.bad("a path past the end"))?;
                let end = tail.iter().take(1024).position(|&c| c == 0).unwrap_or(0);
                FileEntry {
                    data: FileData::External(String::from_utf8_lossy(&tail[..end]).into_owned()),
                    record: None,
                }
            }
            _ => FileEntry {
                data: FileData::Internal(None),
                record: None,
            },
        });
    }
    let mut groups = Vec::new();
    for e in list(0x2105)? {
        let file_id = r.u32(e)?;
        let (embedded, linked) = match files.get(file_id as usize).map(|f| &f.data) {
            Some(FileData::Internal(Some((at, size)))) => group_files(b, *at, *size)?,
            _ => (Vec::new(), Vec::new()),
        };
        groups.push(Group {
            name: name(r.u32(e + 4)?, e + 8)?,
            file: file_id,
            embedded,
            linked,
        });
    }
    Ok(Archive {
        version: r.u32(8)?,
        sounds,
        banks,
        wave_archives,
        groups,
        players,
        files,
        file_block: (file.0, file.1),
        file_record: file.2,
        file_last: file.0 >= table_len
            && blocks
                .values()
                .all(|b| b.0 == file.0 || b.0 + b.1 <= file.0),
        cut: stated > b.len(),
    })
}

/// The files a CGRP at `at` embeds, and the IDs of those it lists without a copy.
fn group_files(b: &[u8], at: usize, size: usize) -> Result<(Vec<Embedded>, Vec<u32>), AudioError> {
    let g = &b[at..at + size];
    let r = Reader::new("CGRP", g);
    if r.get::<4>(0)? != *b"CGRP" {
        return Err(r.bad("a group that is not a CGRP"));
    }
    let (mut info, mut file) = (None, None);
    for i in 0..usize::from(r.u16(0x10)?).min(4) {
        let e = 0x14 + 12 * i;
        match r.u16(e)? {
            // the first of each, as the rebuild takes it
            0x7800 if info.is_none() => info = Some(r.usize(e + 4)?),
            0x7801 if file.is_none() => file = Some(r.usize(e + 4)?),
            _ => {}
        }
    }
    let (Some(info), Some(file)) = (info, file) else {
        return Err(r.bad("missing its INFO or FILE block"));
    };
    let (mut out, mut linked) = (Vec::new(), Vec::new());
    for e in r.table_up_to(info + 8, 100_000)? {
        let offset = r.u32(e + 8)?;
        if offset == u32::MAX {
            linked.push(r.u32(e)?);
            continue;
        }
        let size = r.usize(e + 12)?;
        let local = file + 8 + offset as usize;
        r.get::<0>(
            local
                .checked_add(size)
                .ok_or_else(|| r.bad("a huge file"))?,
        )?;
        out.push(Embedded {
            file: r.u32(e)?,
            at: at + local,
            size,
            record: at + e + 8,
        });
    }
    Ok((out, linked))
}

impl Group {
    /// True if the group holds a copy of file `id`.
    pub fn embeds(&self, id: u32) -> bool {
        self.embedded.iter().any(|e| e.file == id)
    }

    /// True if the group lists file `id` without a copy of it.
    pub fn links(&self, id: u32) -> bool {
        self.linked.contains(&id)
    }

    pub fn embedded_count(&self) -> usize {
        self.embedded.len()
    }

    pub fn linked_count(&self) -> usize {
        self.linked.len()
    }
}

impl Archive {
    /// The bytes of file `id`: its own, else the first group's copy.
    pub fn file<'a>(&self, b: &'a [u8], id: u32) -> Option<&'a [u8]> {
        if let Some(FileData::Internal(Some((at, size)))) =
            self.files.get(id as usize).map(|f| &f.data)
        {
            return b.get(*at..*at + *size);
        }
        self.groups
            .iter()
            .flat_map(|g| &g.embedded)
            .find(|e| e.file == id)
            .and_then(|e| b.get(e.at..e.at + e.size))
    }

    /// How many of its files lie in loose group files that are not there.
    pub fn outside(&self) -> usize {
        self.files
            .iter()
            .filter(|f| matches!(f.data, FileData::Outside(..)))
            .count()
    }

    /// Whether the archive ends before its loose groups: then it can only be read.
    pub fn cut(&self) -> bool {
        self.cut
    }

    /// The paths of the streams the archive names.
    pub fn streams(&self) -> Vec<&str> {
        self.files
            .iter()
            .filter_map(|f| match &f.data {
                FileData::External(p) => Some(p.as_str()),
                FileData::Internal(_) | FileData::Outside(..) => None,
            })
            .collect()
    }

    /// The waves a wave sound plays: its own entry among its CWSD's wave sounds, whose notes name
    /// entries of the CWSD's wave table, as (wave archive index, wave index). Empty for other
    /// sounds, or when the entry does not read (nothing is guessed).
    pub fn sound_waves(&self, b: &[u8], sound: &Sound) -> Vec<(usize, usize)> {
        let cwsd = (sound.kind == SoundKind::Wave)
            .then(|| self.file(b, sound.file).and_then(read_cwsd))
            .flatten();
        as_indices(own_waves(sound, cwsd.as_ref()))
    }

    /// [`Archive::sound_waves`] of every sound, in order, each CWSD read once.
    pub fn all_sound_waves(&self, b: &[u8]) -> Vec<Vec<(usize, usize)>> {
        let cwsds = self.cwsds(b);
        self.sounds
            .iter()
            .map(|s| as_indices(own_waves(s, cwsds.get(&s.file).and_then(Option::as_ref))))
            .collect()
    }

    /// The CWSDs of the wave sounds, each read once, by file ID.
    fn cwsds(&self, b: &[u8]) -> HashMap<u32, Option<Cwsd>> {
        let mut out = HashMap::new();
        for s in self.sounds.iter().filter(|s| s.kind == SoundKind::Wave) {
            out.entry(s.file)
                .or_insert_with(|| self.file(b, s.file).and_then(read_cwsd));
        }
        out
    }

    /// Every wave of every wave archive, named for what plays it: the banks whose CBNK lists the
    /// wave, the sequences that play those banks, and the wave sounds whose CWSD lists it.
    pub fn waves(&self, b: &[u8]) -> Result<Vec<WaveRef>, AudioError> {
        let cwsds = self.cwsds(b);
        let mut users: HashMap<(usize, usize), Vec<String>> = HashMap::new();
        // the labels as they always were: a wave sound counted for every wave of its CWSD, so
        // the waves' names (and the folders exported under them) stay the same
        let mut label_users: HashMap<(usize, usize), Vec<String>> = HashMap::new();
        fn add_to(
            users: &mut HashMap<(usize, usize), Vec<String>>,
            wave: (u32, u32),
            who: Option<&String>,
        ) {
            if let Some(who) = who {
                let list = users.entry((index(wave.0), wave.1 as usize)).or_default();
                if !list.contains(who) {
                    list.push(who.clone());
                }
            }
        }
        let add = |users: &mut HashMap<_, _>, labels: &mut HashMap<_, _>, wave, who| {
            add_to(users, wave, who);
            add_to(labels, wave, who);
        };
        let bank_waves: Vec<Vec<(u32, u32)>> = self
            .banks
            .iter()
            .map(|bank| {
                self.file(b, bank.file)
                    .and_then(|f| wave_table(f, b"CBNK", 0x5800).ok())
                    .unwrap_or_default()
            })
            .collect();
        for (bank, waves) in self.banks.iter().zip(&bank_waves) {
            for &w in waves {
                add(&mut users, &mut label_users, w, bank.name.as_ref());
            }
        }
        for s in &self.sounds {
            match s.kind {
                SoundKind::Sequence => {
                    for &bank in &s.banks {
                        for &w in bank_waves.get(index(bank)).into_iter().flatten() {
                            add(&mut users, &mut label_users, w, s.name.as_ref());
                        }
                    }
                }
                SoundKind::Wave => {
                    let cwsd = cwsds.get(&s.file).and_then(Option::as_ref);
                    for &w in cwsd.map(|c| c.table.as_slice()).unwrap_or_default() {
                        add_to(&mut label_users, w, s.name.as_ref());
                    }
                    for w in own_waves(s, cwsd) {
                        add_to(&mut users, w, s.name.as_ref());
                    }
                }
                SoundKind::Stream => {}
            }
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (i, warc) in self.wave_archives.iter().enumerate() {
            let Some(bytes) = self.file(b, warc.file) else {
                continue;
            };
            let count = crate::cwar::waves(bytes)?.len();
            // the archive's label: its own name, else the first user of any of its waves
            let label = warc
                .name
                .clone()
                .or_else(|| {
                    (0..count)
                        .find_map(|w| label_users.get(&(i, w)).and_then(|u| u.first().cloned()))
                })
                .unwrap_or_else(|| format!("WARC_{i}"));
            let label = if seen.insert(label.clone()) {
                label
            } else {
                format!("{label}~{i}")
            };
            for index in 0..count {
                out.push(WaveRef {
                    archive: i,
                    index,
                    name: format!("{label}/{index:03}"),
                    used_by: users.get(&(i, index)).cloned().unwrap_or_default(),
                });
            }
        }
        Ok(out)
    }
}

/// Where the INFO payload of a CBNK or CWSD (`magic`, its INFO block `kind`) starts.
fn info_base(r: &Reader, magic: &[u8; 4], kind: u16) -> Result<usize, AudioError> {
    if r.get::<4>(0)? != *magic {
        return Err(r.bad("not the expected file"));
    }
    let info = (0..usize::from(r.u16(0x10)?).min(4))
        .map(|i| 0x14 + 12 * i)
        .find(|&e| r.u16(e).is_ok_and(|k| k == kind))
        .map(|e| r.usize(e + 4))
        .transpose()?
        .ok_or_else(|| r.bad("no INFO block"))?;
    Ok(info + 8)
}

#[cfg(test)]
thread_local! {
    /// CWSDs read, for the tests.
    static CWSD_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A CWSD as read once: its wave table (wave archive ID, index), and for each of its wave sounds
/// the waves its notes play (`None` when the entry or one of its notes does not read).
struct Cwsd {
    table: Vec<(u32, u32)>,
    sounds: Vec<Option<Vec<(u32, u32)>>>,
}

fn read_cwsd(b: &[u8]) -> Option<Cwsd> {
    #[cfg(test)]
    CWSD_READS.with(|c| c.set(c.get() + 1));
    let table = wave_table(b, b"CWSD", 0x6800).ok()?;
    let r = Reader::new("CWSD", b);
    let entries = info_base(&r, b"CWSD", 0x6800)
        .ok()
        .and_then(|base| r.reference(base + 8, base).ok().flatten())
        .and_then(|(_, data)| r.table_up_to(data, 100_000).ok())
        .unwrap_or_default();
    let sounds = entries
        .iter()
        .map(|&entry| {
            let (_, notes) = r.reference(entry + 0x10, entry).ok()??;
            let notes = r.table_up_to(notes, 4096).ok()?;
            if notes.is_empty() {
                return None;
            }
            notes
                .iter()
                .map(|&n| table.get(r.usize(n).ok()?).copied())
                .collect()
        })
        .collect();
    Some(Cwsd { table, sounds })
}

/// The waves wave sound `sound` plays in `cwsd`, its CWSD; empty when unknown.
fn own_waves(sound: &Sound, cwsd: Option<&Cwsd>) -> Vec<(u32, u32)> {
    let (SoundKind::Wave, Some(at), Some(cwsd)) = (sound.kind, sound.wave_index, cwsd) else {
        return Vec::new();
    };
    cwsd.sounds
        .get(at as usize)
        .cloned()
        .flatten()
        .unwrap_or_default()
}

fn as_indices(waves: Vec<(u32, u32)>) -> Vec<(usize, usize)> {
    waves
        .into_iter()
        .map(|(warc, i)| (index(warc), i as usize))
        .collect()
}

/// The wave table of a CBNK or CWSD (`magic`, its INFO block `kind`): (wave archive ID, index).
pub(crate) fn wave_table(
    b: &[u8],
    magic: &[u8; 4],
    kind: u16,
) -> Result<Vec<(u32, u32)>, AudioError> {
    let r = Reader::new("CBNK/CWSD", b);
    let base = info_base(&r, magic, kind)?;
    let (_, t) = r
        .reference(base, base)?
        .ok_or_else(|| r.bad("no wave table"))?;
    let n = r.usize(t)?.min(4096);
    (0..n)
        .map(|i| Ok((r.u32(t + 4 + 8 * i)?, r.u32(t + 8 + 8 * i)?)))
        .collect()
}

/// The archive with files replaced: `changes` maps file IDs to their new bytes. Groups that embed
/// a changed file are rebuilt, then the FILE block; every recorded offset and size follows.
pub fn replace(
    b: &[u8],
    archive: &Archive,
    changes: &HashMap<u32, Vec<u8>>,
) -> Result<Vec<u8>, AudioError> {
    if !archive.file_last {
        return Err(AudioError::Unsupported(
            "a sound archive whose FILE block is not last".into(),
        ));
    }
    // the loose groups may hold copies of what changes
    if archive.cut {
        return Err(AudioError::Unsupported(
            "changing a sound archive without its loose group files".into(),
        ));
    }
    for id in changes.keys() {
        if archive.file(b, *id).is_none() {
            return Err(AudioError::format(WHAT, format!("no internal file {id}")));
        }
    }
    // groups first: a group holding a changed file is a changed file itself
    let mut changes = changes.clone();
    // where each embedded file lands inside its rebuilt group: (group file, file) -> offset
    let mut moved: HashMap<(u32, u32), usize> = HashMap::new();
    for g in &archive.groups {
        let Some(FileData::Internal(Some((at, size)))) =
            archive.files.get(g.file as usize).map(|f| f.data.clone())
        else {
            continue;
        };
        if !g.embedded.iter().any(|e| changes.contains_key(&e.file)) {
            for e in &g.embedded {
                moved.insert((g.file, e.file), e.at - at);
            }
            continue;
        }
        let (bytes, places) = rebuild_group(&b[at..at + size], at, &g.embedded, &changes)?;
        for (file, offset) in places {
            moved.insert((g.file, file), offset);
        }
        changes.insert(g.file, bytes);
    }
    // the FILE block: top-level ranges (those inside no other range) in order
    let (file_at, file_size) = archive.file_block;
    let payload = file_at + 8;
    let mut ranges: Vec<(usize, usize, u32)> = archive
        .files
        .iter()
        .enumerate()
        .filter_map(|(id, f)| match f.data {
            // an empty place moves along
            FileData::Internal(Some((at, size))) | FileData::Outside(at, size) => {
                Some((at, size, id as u32))
            }
            _ => None,
        })
        .collect();
    ranges.sort_by_key(|&(at, size, _)| (at, std::cmp::Reverse(size)));
    let mut top: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    // files inside a top-level range: id -> (index of that range, offset inside it)
    let mut inside: HashMap<u32, (usize, usize)> = HashMap::new();
    for (at, size, id) in ranges {
        let last = top.len().saturating_sub(1);
        match top.last_mut() {
            Some((t_at, t_size, ids)) if at == *t_at && size == *t_size => ids.push(id),
            Some((t_at, t_size, _)) if at + size <= *t_at + *t_size => {
                inside.insert(id, (last, at - *t_at));
            }
            _ => top.push((at, size, vec![id])),
        }
    }
    let mut out = b[..payload].to_vec();
    let mut placed = Vec::with_capacity(top.len());
    for (at, size, ids) in &top {
        // keep each file where the original kept it relative to 0x20
        while (out.len() - payload) % 0x20 != (at - payload) % 0x20 {
            out.push(0);
        }
        let bytes = ids
            .iter()
            .find_map(|id| changes.get(id))
            .map_or(&b[*at..*at + *size], |v| v.as_slice());
        placed.push((out.len(), bytes.len()));
        out.extend_from_slice(bytes);
    }
    while (out.len() - file_at) % 0x20 != 0 {
        out.push(0);
    }
    let tail_at = file_at + file_size;
    let new_size = out.len() - file_at;
    out.extend_from_slice(&b[tail_at.min(b.len())..]);
    let put = |out: &mut Vec<u8>, at: usize, v: usize| {
        out[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes())
    };
    put(&mut out, file_at + 4, new_size);
    put(&mut out, archive.file_record + 8, new_size);
    let total = out.len();
    put(&mut out, 0xC, total);
    // every internal file's recorded offset and size
    let group_of: HashMap<usize, u32> = top
        .iter()
        .enumerate()
        .filter_map(|(i, (_, _, ids))| {
            ids.iter()
                .find(|id| archive.groups.iter().any(|g| g.file == **id))
                .map(|id| (i, *id))
        })
        .collect();
    for (id, f) in archive.files.iter().enumerate() {
        let (Some(record), FileData::Internal(Some((_, own))) | FileData::Outside(_, own)) =
            (f.record, &f.data)
        else {
            continue;
        };
        let id = id as u32;
        let (at, size) = if let Some(i) = top.iter().position(|(_, _, ids)| ids.contains(&id)) {
            placed[i]
        } else if let Some(&(i, offset)) = inside.get(&id) {
            let moved_to = group_of.get(&i).and_then(|g| moved.get(&(*g, id))).copied();
            // a file inside another file's bytes can only follow them through a group's table
            let outer_changed = top[i].2.iter().any(|t| changes.contains_key(t));
            if moved_to.is_none() && (changes.contains_key(&id) || outer_changed) {
                return Err(AudioError::Unsupported(format!(
                    "file {id} lies inside another file that is not a group listing it"
                )));
            }
            let offset = moved_to.unwrap_or(offset);
            let size = changes.get(&id).map_or(*own, Vec::len);
            (placed[i].0 + offset, size)
        } else {
            continue;
        };
        put(&mut out, record, at - payload);
        put(&mut out, record + 4, size);
    }
    Ok(out)
}

/// Where each embedded file starts in a rebuilt group: (file ID, offset from the group's start).
type Starts = Vec<(u32, usize)>;

/// A CGRP (at `base` in the archive) with its changed files replaced; also where each embedded
/// file now starts, from the group's start.
fn rebuild_group(
    g: &[u8],
    base: usize,
    embedded: &[Embedded],
    changes: &HashMap<u32, Vec<u8>>,
) -> Result<(Vec<u8>, Starts), AudioError> {
    let r = Reader::new("CGRP", g);
    let mut blocks = Vec::new();
    for i in 0..usize::from(r.u16(0x10)?).min(4) {
        let e = 0x14 + 12 * i;
        blocks.push((r.u16(e)?, r.usize(e + 4)?, r.usize(e + 8)?, e));
    }
    // the first FILE block in the header, as group_files takes it
    let file = *blocks
        .iter()
        .find(|b| b.0 == 0x7801)
        .ok_or_else(|| r.bad("no FILE block"))?;
    let file = &file;
    blocks.sort_by_key(|b| b.1);
    let mut payload = Vec::new();
    let mut places = Vec::new();
    let mut sorted: Vec<&Embedded> = embedded.iter().collect();
    sorted.sort_by_key(|e| e.at);
    let mut done: HashMap<usize, usize> = HashMap::new();
    for e in sorted {
        let offset = match done.get(&e.at) {
            // two IDs on the same bytes cannot change apart
            Some(_)
                if changes.contains_key(&e.file)
                    || embedded
                        .iter()
                        .any(|o| o.at == e.at && changes.contains_key(&o.file)) =>
            {
                return Err(AudioError::Unsupported(format!(
                    "group file {} shares its bytes with another file",
                    e.file
                )));
            }
            Some(&o) => o,
            None => {
                // the payload starts at FILE + 0x20 (offsets from FILE + 8 begin at 0x18)
                payload.resize(payload.len().div_ceil(0x20) * 0x20, 0);
                let o = payload.len();
                let bytes = changes
                    .get(&e.file)
                    .map_or(&g[e.at - base..e.at - base + e.size], |v| v.as_slice());
                payload.extend_from_slice(bytes);
                done.insert(e.at, o);
                o
            }
        };
        places.push((e.file, e.record - base, 0x18 + offset));
    }
    let file_block = crate::cstm::block(b"FILE", 0x20, &payload);
    let mut out = g[..file.1].to_vec();
    let file_at = out.len();
    out.extend_from_slice(&file_block);
    // blocks after FILE keep their bytes, shifted
    let mut after = Vec::new();
    for b2 in blocks.iter().filter(|b2| b2.1 > file.1) {
        after.push((b2.3, out.len(), b2.2));
        // the archive may count a group without its last block's padding, but no more
        if b2.1 > g.len() || b2.1.saturating_add(b2.2) > g.len() + 0x20 {
            return Err(r.bad("a block past the group's end"));
        }
        let end = (b2.1 + b2.2).min(g.len());
        out.extend_from_slice(g.get(b2.1..end).unwrap_or_default());
        out.resize(out.len() + b2.2 - end.saturating_sub(b2.1), 0);
    }
    let put = |out: &mut Vec<u8>, at: usize, v: usize| {
        out[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes())
    };
    put(&mut out, file.3 + 4, file_at);
    put(&mut out, file.3 + 8, file_block.len());
    for (record, at, size) in after {
        put(&mut out, record + 4, at);
        put(&mut out, record + 8, size);
    }
    let total = out.len();
    put(&mut out, 0xC, total);
    let mut starts = Vec::new();
    for (id, record, offset) in places {
        let size = changes.get(&id).map_or_else(
            || embedded.iter().find(|e| e.file == id).map_or(0, |e| e.size),
            Vec::len,
        );
        put(&mut out, record, offset);
        put(&mut out, record + 4, size);
        starts.push((id, file_at + 8 + offset));
    }
    Ok((out, starts))
}

/// Where a CGRP's embedded files start, from the group's FILE block + 8 offset base used by the
/// archive builder: each file's offset from the group's start.
#[doc(hidden)]
#[cfg(any(test, feature = "test-support"))]
pub fn test_group_offsets(g: &[u8]) -> Vec<usize> {
    group_files(g, 0, g.len())
        .map(|(e, _)| e)
        .expect("a valid group")
        .iter()
        .map(|e| e.at)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ArchiveSpec, csar_bytes, cwar_bytes, tone};
    use crate::{cwar, cwav};

    fn warc(len: usize, freq: f64) -> Vec<u8> {
        let w = cwav::write(
            0x0201_0000,
            16_000,
            &[tone(len, 16_000, freq, 9000.0)],
            None,
        )
        .unwrap();
        cwar_bytes(&[w.clone(), w])
    }

    fn spec() -> ArchiveSpec {
        ArchiveSpec {
            wave_archives: vec![warc(300, 200.0), warc(400, 300.0), warc(500, 400.0)],
            extra_sounds: 0,
        }
    }

    #[test]
    fn tables_names_and_users() {
        let s = spec();
        let b = csar_bytes(&s);
        let a = read(&b).unwrap();
        assert_eq!(a.sounds.len(), 5);
        assert_eq!(a.sounds[0].name.as_deref(), Some("SE_SEQ"));
        assert_eq!(a.sounds[0].kind, SoundKind::Sequence);
        assert_eq!(a.banks[0].name.as_deref(), Some("BANK_A"));
        assert_eq!(a.streams(), vec!["stream/x.bcstm"]);
        for (i, w) in s.wave_archives.iter().enumerate() {
            assert_eq!(
                a.file(&b, a.wave_archives[i].file).unwrap(),
                &w[..],
                "warc {i}"
            );
        }
        let waves = a.waves(&b).unwrap();
        let names: Vec<&str> = waves.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "BANK_A/000",
                "BANK_A/001",
                "SE_WAVE/000",
                "SE_WAVE/001",
                "WARC_2/000",
                "WARC_2/001"
            ]
        );
        assert_eq!(waves[0].used_by, ["BANK_A", "SE_SEQ"]);
        assert!(waves[4].used_by.is_empty());
    }

    #[test]
    fn an_archive_without_names_reads_and_is_rebuilt() {
        let mut b = csar_bytes(&spec());
        // its STRG row stays, without a place
        assert_eq!(b[0x14..0x16], [0x00, 0x20]);
        b[0x18..0x20].fill(0xFF);
        let a = read(&b).unwrap();
        assert_eq!(a.sounds.len(), 5);
        assert!(a.sounds.iter().all(|s| s.name.is_none()));
        assert_eq!(a.waves(&b).unwrap()[0].name, "WARC_0/000");
        let id = a.wave_archives[0].file;
        let new = warc(900, 500.0);
        let out = replace(&b, &a, &HashMap::from([(id, new.clone())])).unwrap();
        assert_eq!(read(&out).unwrap().file(&out, id).unwrap(), new);
        assert_eq!(out[0x18..0x20], [0xFF; 8]);
    }

    #[test]
    fn an_archive_cut_on_purpose_reads_and_is_not_written() {
        let mut b = csar_bytes(&spec());
        let cut = b.windows(4).rposition(|w| w == b"CSEQ").unwrap();
        b.truncate(cut);
        let a = read(&b).unwrap();
        assert_eq!(a.outside(), 1);
        assert_eq!(a.waves(&b).unwrap().len(), 6);
        let id = a.wave_archives[0].file;
        let same = a.file(&b, id).unwrap().to_vec();
        assert!(replace(&b, &a, &HashMap::from([(id, same)])).is_err());
        // cut without the header saying so, it is broken
        let len = (b.len() as u32).to_le_bytes();
        b[0xC..0x10].copy_from_slice(&len);
        assert!(read(&b).is_err());
    }

    #[test]
    fn sound_players_volumes_and_priorities() {
        let b = csar_bytes(&spec());
        let a = read(&b).unwrap();
        let names: Vec<&str> = a.players.iter().filter_map(|p| p.name.as_deref()).collect();
        assert_eq!(names, ["PLAYER_SE", "PLAYER_BGM"]);
        assert_eq!(a.players[0].voices, Some(4));
        let wave = &a.sounds[1];
        assert_eq!(wave.name.as_deref(), Some("SE_WAVE"));
        assert_eq!(index(wave.player), 0);
        assert_eq!(wave.volume, Some(96));
        assert_eq!(wave.priority, Some(64));
        assert_eq!(wave.actor, Some(0));
        let stream = &a.sounds[2];
        assert_eq!(index(stream.player), 1);
        assert_eq!((stream.volume, stream.priority), (Some(127), Some(32)));
        // the wave sounds and the wave each plays
        assert_eq!(a.sound_waves(&b, wave), [(1, 0)]);
        assert_eq!(a.sound_waves(&b, &a.sounds[3]), [(1, 0)]);
        assert_eq!(a.sound_waves(&b, &a.sounds[4]), [(1, 1), (1, 0)]);
        assert!(a.sound_waves(&b, stream).is_empty());
    }

    #[test]
    fn wave_sounds_of_one_cwsd_play_their_own_waves() {
        let b = csar_bytes(&spec());
        let a = read(&b).unwrap();
        let waves = a.waves(&b).unwrap();
        // the names stay as before; each wave is used by its own sounds only
        assert_eq!(waves[2].name, "SE_WAVE/000");
        assert_eq!(waves[2].used_by, ["SE_WAVE", "SE_WAVE_LOUD", "SE_WAVE_B"]);
        assert_eq!(waves[3].name, "SE_WAVE/001");
        assert_eq!(waves[3].used_by, ["SE_WAVE_B"]);
    }

    #[test]
    fn a_shared_cwsd_is_read_once() {
        let mut s = spec();
        s.extra_sounds = 200;
        let b = csar_bytes(&s);
        let a = read(&b).unwrap();
        let before = CWSD_READS.with(std::cell::Cell::get);
        let all = a.all_sound_waves(&b);
        assert_eq!(CWSD_READS.with(std::cell::Cell::get) - before, 1);
        assert_eq!(all.len(), a.sounds.len());
        assert_eq!(all[4], [(1, 1), (1, 0)]);
        for (sound, waves) in a.sounds.iter().zip(&all) {
            assert_eq!(&a.sound_waves(&b, sound), waves);
        }
        let before = CWSD_READS.with(std::cell::Cell::get);
        a.waves(&b).unwrap();
        assert_eq!(CWSD_READS.with(std::cell::Cell::get) - before, 1);
    }

    #[test]
    fn a_wave_sound_whose_index_does_not_read_plays_nothing_known() {
        let b = csar_bytes(&spec());
        let mut a = read(&b).unwrap();
        a.sounds[1].wave_index = Some(7);
        assert!(a.sound_waves(&b, &a.sounds[1]).is_empty());
        a.sounds[1].wave_index = None;
        assert!(a.sound_waves(&b, &a.sounds[1]).is_empty());
    }

    #[test]
    fn groups_embed_or_link_files() {
        let b = csar_bytes(&spec());
        let a = read(&b).unwrap();
        let g: Vec<&str> = a.groups.iter().filter_map(|g| g.name.as_deref()).collect();
        assert_eq!(g, ["GROUP_A", "GROUP_B"]);
        assert!(a.groups[0].embeds(1) && !a.groups[0].links(1));
        assert!(a.groups[1].links(1) && !a.groups[1].embeds(1));
        assert_eq!(
            (a.groups[0].embedded_count(), a.groups[0].linked_count()),
            (2, 0)
        );
        assert_eq!(
            (a.groups[1].embedded_count(), a.groups[1].linked_count()),
            (0, 2)
        );
    }

    #[test]
    fn many_sounds_read() {
        let mut s = spec();
        s.extra_sounds = 1000;
        let b = csar_bytes(&s);
        let a = read(&b).unwrap();
        assert_eq!(a.sounds.len(), 1005);
        assert_eq!(a.sounds[1004].name.as_deref(), Some("SE_EXTRA_0999"));
    }

    fn check_replace(id: u32, new: &[u8]) {
        let s = spec();
        let b = csar_bytes(&s);
        let a = read(&b).unwrap();
        let changes = HashMap::from([(id, new.to_vec())]);
        let out = replace(&b, &a, &changes).unwrap();
        let back = read(&out).unwrap();
        assert_eq!(back.file(&out, id).unwrap(), new);
        for g in &back.groups {
            for e in &g.embedded {
                let want = if e.file == id {
                    new
                } else {
                    a.file(&b, e.file).unwrap()
                };
                assert_eq!(
                    &out[e.at..e.at + e.size],
                    want,
                    "group copy of file {}",
                    e.file
                );
            }
        }
        for other in [0u32, 1, 2, 3, 6] {
            if other != id {
                assert_eq!(back.file(&out, other), a.file(&b, other), "file {other}");
            }
        }
        assert_eq!(
            u32::from_le_bytes(out[0xC..0x10].try_into().unwrap()) as usize,
            out.len()
        );
        assert_eq!(out.len() % 0x20, 0);
        for f in &back.files {
            if let FileData::Internal(Some((at, _))) = f.data {
                assert_eq!(at % 0x20, 0, "files stay aligned");
            }
        }
        let waves = back.waves(&out).unwrap();
        assert_eq!(waves.len(), 6);
    }

    #[test]
    fn replacing_a_wave_archive_inside_the_group_updates_both_views() {
        check_replace(0, &warc(2000, 250.0));
    }

    #[test]
    fn replacing_a_wave_archive_only_the_group_holds() {
        check_replace(1, &warc(50, 250.0));
    }

    #[test]
    fn replacing_a_standalone_wave_archive() {
        check_replace(6, &warc(3000, 250.0));
    }

    #[test]
    fn broken_archives_are_errors() {
        let b = csar_bytes(&spec());
        for cut in [4, 0x50, 0x200, b.len() / 2] {
            assert!(read(&b[..cut]).is_err(), "cut {cut:#x}");
        }
        let a = read(&b).unwrap();
        assert!(replace(&b, &a, &HashMap::from([(5, vec![0u8; 4])])).is_err());
        let _ = cwar::waves;
    }

    #[test]
    fn crafted_fields_are_errors_not_panics() {
        let b = csar_bytes(&spec());
        let file = u32::from_le_bytes(b[0x30..0x34].try_into().unwrap()) as usize;
        let new = warc(100, 250.0);
        let bad = crate::testing::panics_on_mutations(&b, 0..file + 0x400, |m| {
            if let Ok(a) = read(m) {
                let _ = a.waves(m);
                let _ = replace(m, &a, &HashMap::from([(0, new.clone()), (6, new.clone())]));
            }
        });
        assert!(
            bad.is_empty(),
            "{} panics, first {:?}",
            bad.len(),
            &bad[..bad.len().min(8)]
        );
    }
}
