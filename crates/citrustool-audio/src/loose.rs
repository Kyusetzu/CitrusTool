//! Sound archives cut on purpose (Mario Kart 7). Such a file states its whole size but ends before
//! its groups, which lie beside it, each as `<name of the group>.bcgrp`. Their entries in the file
//! table stay: joined, every loose group stands at its place again and the archive reads and is
//! rebuilt like any other; split, it is the short file and its groups again. The place of a group
//! that is not there stays zero ([`crate::csar::FileData::Outside`]).

use crate::AudioError;
use crate::csar::{Archive, FileData};

/// What a loose group's file is called: the group's name and this.
pub const EXTENSION: &str = "bcgrp";

/// Joined, an archive is not larger than this (the games' has 27 MB).
const MAX: usize = 128 << 20;

/// A group past the archive's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    pub name: String,
    /// Its place in the archive's file table.
    pub file: u32,
    pub at: usize,
    pub size: usize,
}

/// The size the archive that starts as `head` states, when it is one.
fn stated(head: &[u8]) -> Option<usize> {
    let size = head.get(0xC..0x10)?.try_into().ok()?;
    head.starts_with(b"CSAR")
        .then(|| u32::from_le_bytes(size) as usize)
}

/// Whether a file of `len` bytes that starts as `head` is a sound archive that ends early.
pub fn is_cut(head: &[u8], len: u64) -> bool {
    stated(head).is_some_and(|s| s as u64 > len)
}

/// The groups past the end of the cut archive `a`, in the order of their places.
pub fn groups(a: &Archive) -> Vec<Loose> {
    let mut out: Vec<Loose> = Vec::new();
    for g in &a.groups {
        let Some(FileData::Outside(at, size)) = a.files.get(g.file as usize).map(|f| &f.data)
        else {
            continue;
        };
        if let Some(name) = &g.name
            && out.iter().all(|l| l.file != g.file)
        {
            out.push(Loose {
                name: name.clone(),
                file: g.file,
                at: *at,
                size: *size,
            });
        }
    }
    out.sort_by_key(|l| (l.at, l.file));
    out
}

/// The cut archive `b` at its whole size, with each group of `found` (its bytes by its place in the
/// file table) where it belongs.
pub fn join(b: &[u8], groups: &[Loose], found: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, AudioError> {
    let bad = |why: &str| AudioError::format("BCSAR", why);
    let whole = stated(b)
        .filter(|&s| s <= MAX)
        .ok_or_else(|| bad("an impossible size"))?;
    let mut out = b.to_vec();
    out.resize(whole.max(b.len()), 0);
    for (file, bytes) in found {
        let place = groups
            .iter()
            .find(|g| g.file == *file && g.size == bytes.len() && g.at >= b.len())
            .and_then(|g| out.get_mut(g.at..g.at + g.size))
            .ok_or_else(|| bad("a loose group that has no place"))?;
        place.copy_from_slice(bytes);
    }
    Ok(out)
}

/// The joined archive `b` (read as `a`) as the file that ends before its `loose` groups (by their
/// places in the file table), and those groups' bytes in that order.
pub fn split(b: &[u8], a: &Archive, loose: &[u32]) -> Result<(Vec<u8>, Vec<Vec<u8>>), AudioError> {
    let place = |id: u32| match a.files.get(id as usize).map(|f| &f.data) {
        Some(FileData::Internal(Some((at, size))) | FileData::Outside(at, size)) => {
            Some((*at, *size))
        }
        _ => None,
    };
    let bad = || AudioError::Unsupported("a sound archive whose loose groups are not last".into());
    let mut places = Vec::new();
    for &id in loose {
        places.push(place(id).ok_or_else(bad)?);
    }
    let cut = places.iter().map(|p| p.0).min().ok_or_else(bad)?;
    // whatever lies behind has to be one of the groups or part of one
    for id in 0..a.files.len() as u32 {
        let Some((at, size)) = place(id) else {
            continue;
        };
        let inside = places.iter().any(|p| p.0 <= at && at + size <= p.0 + p.1);
        if at + size > cut && !inside {
            return Err(bad());
        }
    }
    let mut out = Vec::new();
    for (at, size) in places {
        out.push(b.get(at..at + size).ok_or_else(bad)?.to_vec());
    }
    Ok((b[..cut].to_vec(), out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csar;
    use crate::testing::loose_archive;
    use std::collections::HashMap;

    #[test]
    fn a_cut_archive_joins_and_splits_byte_for_byte() {
        let (b, parts) = loose_archive();
        assert!(is_cut(&b[..0x10], b.len() as u64));
        let a = csar::read(&b).unwrap();
        assert!(a.cut());
        let groups = groups(&a);
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["GROUP_A", "GROUP_B"]);
        let ids: Vec<u32> = groups.iter().map(|g| g.file).collect();
        let found: Vec<(u32, Vec<u8>)> = ids
            .iter()
            .copied()
            .zip(parts.iter().map(|p| p.1.clone()))
            .collect();
        let whole = join(&b, &groups, &found).unwrap();
        let w = csar::read(&whole).unwrap();
        assert!(!w.cut());
        assert_eq!(w.outside(), 0);
        assert_eq!(w.waves(&whole).unwrap().len(), 6);
        let (short, split_parts) = split(&whole, &w, &ids).unwrap();
        assert_eq!(short, b);
        assert!(split_parts.iter().zip(&parts).all(|(s, p)| *s == p.1));

        // a file in a group grows: the table and the groups follow
        let id = w.wave_archives[1].file;
        let old = w.file(&whole, id).unwrap().to_vec();
        let mut new = old.clone();
        new.resize(old.len() + 0x40, 0);
        let out = csar::replace(&whole, &w, &HashMap::from([(id, new.clone())])).unwrap();
        let o = csar::read(&out).unwrap();
        let (short, split_parts) = split(&out, &o, &ids).unwrap();
        assert_eq!(short.len(), b.len());
        assert_ne!(short, b);
        assert_eq!(split_parts[0].len(), parts[0].1.len() + 0x40);
        assert_eq!(split_parts[1], parts[1].1);
        let a = csar::read(&short).unwrap();
        let sizes: Vec<usize> = super::groups(&a).iter().map(|g| g.size).collect();
        assert_eq!(sizes, split_parts.iter().map(Vec::len).collect::<Vec<_>>());
    }

    #[test]
    fn a_group_that_is_not_there_leaves_its_place_empty() {
        let (b, parts) = loose_archive();
        let a = csar::read(&b).unwrap();
        let groups = groups(&a);
        let found = [(groups[1].file, parts[1].1.clone())];
        let whole = join(&b, &groups, &found).unwrap();
        let w = csar::read(&whole).unwrap();
        // the group and the wave archive that lies in it
        assert_eq!(w.outside(), 2);
        assert!(!w.cut());
        assert!(w.file(&whole, w.wave_archives[1].file).is_none());
        // what is there can change, the empty place moves along
        let id = w.wave_archives[2].file;
        let mut new = w.file(&whole, id).unwrap().to_vec();
        new.resize(new.len() + 0x40, 0);
        let out = csar::replace(&whole, &w, &HashMap::from([(id, new.clone())])).unwrap();
        let o = csar::read(&out).unwrap();
        assert_eq!(o.outside(), 2);
        assert_eq!(o.file(&out, id).unwrap(), new);
        let ids: Vec<u32> = groups.iter().map(|g| g.file).collect();
        let (short, pieces) = split(&out, &o, &ids).unwrap();
        assert_eq!(short.len(), b.len() + 0x40);
        assert!(pieces[0].iter().all(|&v| v == 0));
        assert_eq!(pieces[1], parts[1].1);
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let (b, parts) = loose_archive();
        let a = csar::read(&b).unwrap();
        let groups = groups(&a);
        let short = parts[0].1[1..].to_vec();
        assert!(join(&b, &groups, &[(groups[0].file, short)]).is_err());
        assert!(join(&b, &groups, &[(99, parts[0].1.clone())]).is_err());
        let mut huge = b.clone();
        huge[0xC..0x10].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(join(&huge, &groups, &[]).is_err());
        assert!(split(&b, &a, &[]).is_err());
        assert!(split(&b, &a, &[99]).is_err());
        // the first file of all is no group behind the rest
        let whole = join(&b, &groups, &[]).unwrap();
        let w = csar::read(&whole).unwrap();
        assert!(split(&whole, &w, &[2]).is_err());
    }
}
