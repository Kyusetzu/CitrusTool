//! The verdict cache: what a listing found out about a loose project file at a cost (its kind
//! after a check of its whole packed stream, its head unpacked, whether an archive holds
//! textures), kept per tool under [`VERDICTS`]. Each verdict is keyed by the file's project path
//! and its state ([`Stamp`]): size, modified and changed times with nanoseconds, inode and
//! device.
//!
//! On the filesystems whose changed time is one ([`KEEPS_CHANGE_TIMES`]: ext4, btrfs, XFS, F2FS,
//! tmpfs, ZFS, bcachefs on Linux), any write of a file, by CitrusTool or anything else,
//! sets its changed time, and no program can set that time back. A file whose times lie less
//! than [`RACY`] before it is judged is not kept, so a second write in the same clock tick
//! cannot leave a kept state as it was. A file judged later is written, if ever, in a later
//! tick, and its state changes. This is why writes need not drop entries one by one, as they do
//! for the walk cache. Elsewhere (vfat and exFAT, as on SD cards, whose "changed time" a write
//! may leave; NFS, whose client may show a changed time from before another client's write;
//! FUSE mounts such as ntfs-3g or sshfs; vboxsf, 9p; any other system) no verdict is kept at
//! all.
//!
//! A verdict is what the tool's code made of the file, so each cache file names the version of
//! the judging code it was made by ([`Verdicts::open`]): a tool bumps its version with any change
//! to how it judges, and a cache made by another version is no cache.
//!
//! A cache file that cannot be read, or that breaks a bound, is no cache, and the listing judges
//! every file as without one. Values are the tools' own bytes: each tool checks what it reads
//! back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where the verdict caches live, project-relative: one file per tool.
pub const VERDICTS: &str = ".citrus/loose-verdicts";

/// The first bytes of a cache file: its format and version. The version of the tool's judging
/// code follows ([`Verdicts::open`]).
const MAGIC: &[u8; 8] = b"CTVERD\x00\x02";

/// The largest cache file read or written.
const MAX_FILE: u64 = 64 << 20;

/// The most verdicts one cache file may hold.
const MAX_ENTRIES: usize = 1 << 20;

/// The largest value one verdict may hold.
pub const MAX_VALUE: usize = 64 * 1024;

/// The longest project path a verdict is kept for.
const MAX_PATH: usize = 4096;

/// How long a file must have stayed as it is before its verdict is kept.
pub const RACY: std::time::Duration = std::time::Duration::from_secs(2);

/// The state of a file a verdict holds for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    inode: u64,
    device: u64,
}

const STAMP_LEN: usize = 8 * 7;

impl Stamp {
    /// The state of the file at `path` when it may be judged for the cache. None when the file
    /// cannot be read, or changed less than [`RACY`] ago, or the system tells no changed time.
    pub fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok()?;
        let stamp = Stamp::from_meta(&meta)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let settled = |(secs, _): (i64, i64)| {
            fresh_trusted() || i128::from(secs) + (RACY.as_secs() as i128) < now.as_secs() as i128
        };
        (settled(stamp.modified) && settled(stamp.changed)).then_some(stamp)
    }

    /// The state of the file at `path` as it is now, however recently it changed: for a memo
    /// within one run, which a write in the same clock tick may not move on every filesystem
    /// but whose changed time and inode a copy that keeps the modified time does move.
    pub fn current(path: &Path) -> Option<Stamp> {
        Stamp::from_meta(&std::fs::metadata(path).ok()?)
    }

    #[cfg(unix)]
    fn from_meta(meta: &std::fs::Metadata) -> Option<Stamp> {
        use std::os::unix::fs::MetadataExt;
        Some(Stamp {
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            inode: meta.ino(),
            device: meta.dev(),
        })
    }

    #[cfg(not(unix))]
    fn from_meta(_meta: &std::fs::Metadata) -> Option<Stamp> {
        None
    }

    fn encode(&self, b: &mut Vec<u8>) {
        for v in [
            self.len,
            self.modified.0 as u64,
            self.modified.1 as u64,
            self.changed.0 as u64,
            self.changed.1 as u64,
            self.inode,
            self.device,
        ] {
            b.extend(v.to_le_bytes());
        }
    }

    fn decode(s: &[u8]) -> Option<Stamp> {
        let v = |i: usize| -> Option<u64> {
            Some(u64::from_le_bytes(
                s.get(i * 8..i * 8 + 8)?.try_into().ok()?,
            ))
        };
        Some(Stamp {
            len: v(0)?,
            modified: (v(1)? as i64, v(2)? as i64),
            changed: (v(3)? as i64, v(4)? as i64),
            inode: v(5)?,
            device: v(6)?,
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TRUST_FRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// For tests, whose files are all just written: on this thread, keep verdicts of files however
/// recently they changed ([`RACY`] does not apply).
#[cfg(any(test, feature = "test-support"))]
pub fn trust_fresh_files(on: bool) {
    TRUST_FRESH.with(|t| t.set(on));
}

fn fresh_trusted() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    return TRUST_FRESH.with(std::cell::Cell::get);
    #[cfg(not(any(test, feature = "test-support")))]
    false
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FS_TYPE: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// For tests: on this thread, take `f_type` as the type of every project's filesystem
/// ([`Verdicts::open`]); None asks the system again.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend_fs_type(f_type: Option<i64>) {
    FS_TYPE.with(|t| t.set(f_type));
}

/// The Linux filesystem types (`statfs` `f_type`) whose changed time every write sets: ext4
/// (also ext2/3), btrfs, XFS, F2FS, tmpfs, ZFS and bcachefs.
pub const KEEPS_CHANGE_TIMES: [i64; 7] = [
    0xEF53,
    0x9123_683E,
    0x5846_5342,
    0xF2F5_2010,
    0x0102_1994,
    0x2FC1_2FC1,
    0xCA45_1A4E,
];

/// Whether the filesystem of the project at `root` keeps changed times verdicts may rely on.
fn keeps_change_times(root: &Path) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(t) = FS_TYPE.with(std::cell::Cell::get) {
        return KEEPS_CHANGE_TIMES.contains(&t);
    }
    fs_type(root).is_some_and(|t| KEEPS_CHANGE_TIMES.contains(&t))
}

/// The `statfs` type of the filesystem holding `path`.
#[cfg(target_os = "linux")]
fn fs_type(path: &Path) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `c` is a NUL-terminated path and `st` room for one `statfs`, which the call fills
    // when it returns 0
    let ok = unsafe { libc::statfs(c.as_ptr(), st.as_mut_ptr()) } == 0;
    // SAFETY: filled by the call above
    #[allow(clippy::unnecessary_cast)]
    ok.then(|| unsafe { st.assume_init() }.f_type as i64)
}

#[cfg(not(target_os = "linux"))]
fn fs_type(_path: &Path) -> Option<i64> {
    None
}

/// One tool's verdicts of one project, as read at the start of a listing and grown by it.
#[derive(Debug, Default)]
pub struct Verdicts {
    /// Where it is kept; `None` when no cache is kept.
    path: Option<PathBuf>,
    /// The version of the judging code the verdicts are made by.
    judge: u32,
    known: HashMap<String, (Stamp, Vec<u8>)>,
    grown: bool,
    /// The paths this listing asked about or kept a verdict for.
    asked: std::collections::HashSet<String>,
}

impl Verdicts {
    /// No cache: nothing is found, nothing kept.
    pub fn none() -> Verdicts {
        Verdicts::default()
    }

    /// The verdicts `tool` keeps for the project at `root`, made by the version `judge` of its
    /// judging code (none when its file cannot be read, breaks a bound or was made by another
    /// version).
    pub fn open(root: &Path, tool: &str, judge: u32) -> Verdicts {
        if !keeps_change_times(root) {
            return Verdicts::none();
        }
        let Ok(path) = crate::members::safe_under(root, VERDICTS, &format!("{tool}.bin")) else {
            return Verdicts::none();
        };
        let known = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file() && m.len() <= MAX_FILE)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|b| decode(&b, judge))
            .unwrap_or_default();
        Verdicts {
            path: Some(path),
            judge,
            known,
            grown: false,
            asked: Default::default(),
        }
    }

    /// The verdict kept for the file at the project path `rel` in the state `stamp`.
    pub fn get(&mut self, rel: &str, stamp: &Stamp) -> Option<&[u8]> {
        if self.path.is_some() && !self.asked.contains(rel) {
            self.asked.insert(rel.to_string());
        }
        self.known
            .get(rel)
            .filter(|(s, _)| s == stamp)
            .map(|(_, v)| v.as_slice())
    }

    /// Keeps `value` as the verdict for the file at `rel` in the state `stamp`, unless it
    /// breaks a bound.
    pub fn put(&mut self, rel: &str, stamp: Stamp, value: Vec<u8>) {
        if self.path.is_none() || value.len() > MAX_VALUE || rel.len() > MAX_PATH {
            return;
        }
        self.asked.insert(rel.to_string());
        if self.known.get(rel) == Some(&(stamp, value.clone())) {
            return;
        }
        if !self.known.contains_key(rel) && self.known.len() >= MAX_ENTRIES {
            return;
        }
        self.known.insert(rel.to_string(), (stamp, value));
        self.grown = true;
    }

    /// [`Self::save`] after a listing that asked about every file it lists.
    pub fn save_listing(&mut self) {
        let before = self.known.len();
        let asked = &self.asked;
        self.known.retain(|rel, _| asked.contains(rel));
        self.grown |= self.known.len() != before;
        self.save();
    }

    /// Writes the cache when the listing added to it. A cache that cannot be written is none.
    pub fn save(&mut self) {
        let (Some(path), true) = (&self.path, self.grown) else {
            return;
        };
        let _ = crate::walk_cache::write_whole(path, &encode(self.judge, &self.known), MAX_FILE);
        self.grown = false;
    }
}

fn encode(judge: u32, known: &HashMap<String, (Stamp, Vec<u8>)>) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend(judge.to_le_bytes());
    b.extend((known.len() as u32).to_le_bytes());
    let mut sorted: Vec<_> = known.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    for (rel, (stamp, value)) in sorted {
        b.extend((rel.len() as u32).to_le_bytes());
        b.extend(rel.as_bytes());
        stamp.encode(&mut b);
        b.extend((value.len() as u32).to_le_bytes());
        b.extend(value);
    }
    b
}

fn decode(b: &[u8], judge: u32) -> Option<HashMap<String, (Stamp, Vec<u8>)>> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at.checked_add(n)?)?;
        at += n;
        Some(s)
    };
    if take(MAGIC.len())? != MAGIC {
        return None;
    }
    let u32_of = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap_or([0; 4])) as usize;
    if u32_of(take(4)?) != judge as usize {
        return None;
    }
    let n = u32_of(take(4)?);
    if n > MAX_ENTRIES {
        return None;
    }
    let mut known = HashMap::with_capacity(n.min(1 << 16));
    for _ in 0..n {
        let p = u32_of(take(4)?);
        if p > MAX_PATH {
            return None;
        }
        let rel = String::from_utf8(take(p)?.to_vec()).ok()?;
        let stamp = Stamp::decode(take(STAMP_LEN)?)?;
        let v = u32_of(take(4)?);
        if v > MAX_VALUE {
            return None;
        }
        let value = take(v)?.to_vec();
        if known.insert(rel, (stamp, value)).is_some() {
            return None;
        }
    }
    take(1).is_none().then_some(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let rel = "0000/romfs/a.bin".to_string();
        std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
        std::fs::write(dir.path().join(&rel), b"abc").unwrap();
        (dir, rel)
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_verdict_is_kept_for_the_state_it_was_made_for() {
        trust_fresh_files(true);
        let (dir, rel) = project();
        let file = dir.path().join(&rel);
        let stamp = Stamp::of(&file).unwrap();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        assert_eq!(v.get(&rel, &stamp), None);
        v.put(&rel, stamp, b"yes".to_vec());
        v.save();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        assert_eq!(v.get(&rel, &stamp), Some(b"yes".as_slice()));
        // a write of the same size changes the changed time
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&file, b"abd").unwrap();
        let now = Stamp::of(&file).unwrap();
        assert_ne!(now, stamp);
        assert_eq!(v.get(&rel, &now), None);
        // a file replaced by another (renamed into place) too
        let other = dir.path().join("0000/romfs/b.bin");
        std::fs::write(&other, b"abd").unwrap();
        std::fs::rename(&other, &file).unwrap();
        assert_ne!(Stamp::of(&file).unwrap(), now);
        trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_cache_made_by_another_judging_version_or_format_is_none() {
        trust_fresh_files(true);
        let (dir, rel) = project();
        let stamp = Stamp::of(&dir.path().join(&rel)).unwrap();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        v.put(&rel, stamp, b"yes".to_vec());
        v.save();
        assert_eq!(Verdicts::open(dir.path(), "t", 2).get(&rel, &stamp), None);
        let mut same = Verdicts::open(dir.path(), "t", 1);
        assert_eq!(same.get(&rel, &stamp), Some(b"yes".as_slice()));
        // a file of the format before (no version) is none
        let cache = dir.path().join(VERDICTS).join("t.bin");
        let mut old = b"CTVERD\x00\x01".to_vec();
        old.extend(std::fs::read(&cache).unwrap()[12..].iter());
        std::fs::write(&cache, old).unwrap();
        assert_eq!(Verdicts::open(dir.path(), "t", 1).get(&rel, &stamp), None);
        // a cache another version writes over is the new version's alone
        let mut v = Verdicts::open(dir.path(), "t", 2);
        v.put(&rel, stamp, b"no".to_vec());
        v.save();
        assert_eq!(Verdicts::open(dir.path(), "t", 1).get(&rel, &stamp), None);
        assert_eq!(
            Verdicts::open(dir.path(), "t", 2).get(&rel, &stamp),
            Some(b"no".as_slice())
        );
        trust_fresh_files(false);
    }

    #[test]
    fn a_file_changed_just_now_is_not_judged_for_the_cache() {
        trust_fresh_files(false);
        let (dir, rel) = project();
        assert_eq!(Stamp::of(&dir.path().join(rel)), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_project_on_a_filesystem_without_change_times_keeps_no_verdicts() {
        trust_fresh_files(true);
        let (dir, rel) = project();
        let stamp = Stamp::of(&dir.path().join(&rel)).unwrap();
        // vfat
        pretend_fs_type(Some(0x4d44));
        let mut v = Verdicts::open(dir.path(), "t", 1);
        v.put(&rel, stamp, b"yes".to_vec());
        v.save();
        pretend_fs_type(None);
        assert!(
            !dir.path().join(VERDICTS).exists(),
            "a cache written on vfat"
        );
        // NFS: a client's attribute cache may show a changed time from before a write
        pretend_fs_type(Some(0x6969));
        let mut v = Verdicts::open(dir.path(), "t", 1);
        v.put(&rel, stamp, b"yes".to_vec());
        v.save();
        pretend_fs_type(None);
        assert!(
            !dir.path().join(VERDICTS).exists(),
            "a cache written on NFS"
        );
        trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_listing_drops_the_verdicts_of_files_it_no_longer_lists() {
        trust_fresh_files(true);
        let (dir, rel) = project();
        let other = "0000/romfs/b.bin";
        std::fs::write(dir.path().join(other), b"b").unwrap();
        let (a, b) = (
            Stamp::of(&dir.path().join(&rel)).unwrap(),
            Stamp::of(&dir.path().join(other)).unwrap(),
        );
        let mut v = Verdicts::open(dir.path(), "t", 1);
        v.put(&rel, a, b"a".to_vec());
        v.put(other, b, b"b".to_vec());
        v.save();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        assert!(v.get(&rel, &a).is_some());
        v.save_listing();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        assert_eq!(
            v.get(other, &b),
            None,
            "a file the last listing did not ask about"
        );
        assert!(v.get(&rel, &a).is_some());
        trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_hostile_cache_is_ignored() {
        trust_fresh_files(true);
        let (dir, rel) = project();
        let stamp = Stamp::of(&dir.path().join(&rel)).unwrap();
        let mut v = Verdicts::open(dir.path(), "t", 1);
        v.put(&rel, stamp, b"yes".to_vec());
        let good = encode(1, &v.known);
        assert!(decode(&good, 1).is_some());
        let cache = dir.path().join(VERDICTS).join("t.bin");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let mut huge_count = good.clone();
        huge_count[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut huge_value = good.clone();
        let value_len = good.len() - 3 - 4;
        huge_value[value_len..value_len + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut trailing = good.clone();
        trailing.push(0);
        let mut magic = good.clone();
        magic[0] = b'X';
        for (i, bad) in [huge_count, huge_value, trailing, magic]
            .into_iter()
            .chain((0..good.len()).map(|n| good[..n].to_vec()))
            .enumerate()
        {
            std::fs::write(&cache, &bad).unwrap();
            let mut v = Verdicts::open(dir.path(), "t", 1);
            assert_eq!(v.get(&rel, &stamp), None, "case {i}");
        }
        // a cache behind a link that leads nowhere is not read
        #[cfg(unix)]
        {
            std::fs::remove_dir_all(dir.path().join(VERDICTS)).unwrap();
            std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join(VERDICTS)).unwrap();
            let mut v = Verdicts::open(dir.path(), "t", 1);
            v.put(&rel, stamp, b"yes".to_vec());
            v.save();
            assert!(!dir.path().join("gone").exists());
        }
        trust_fresh_files(false);
    }
}
