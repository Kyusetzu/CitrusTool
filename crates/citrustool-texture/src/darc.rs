//! DARC (`.arc`): an archive of named files. It lives in `citrustool_archive::darc` with the
//! other containers; this module keeps Texture's names and error type for its callers.

pub use citrustool_archive::darc::{DarcFile, is_darc};
use citrustool_archive::{ArchiveError, darc};

use crate::TextureError;

/// An archive error as Texture reports it: a format fault keeps its text.
fn texture(e: ArchiveError) -> TextureError {
    match e {
        ArchiveError::Format { what, why } => TextureError::Format { what, why },
        e => e.into(),
    }
}

/// The files of a DARC, in table order.
pub fn files(b: &[u8]) -> Result<Vec<DarcFile>, TextureError> {
    darc::files(b).map_err(texture)
}

/// The archive with `file` replaced by `data` of the same size.
pub fn replace(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    darc::replace(b, file, data).map_err(texture)
}

/// The archive with `file` holding `data` of any size (see [`darc::resized`]).
pub fn resized(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    darc::resized(b, file, data).map_err(texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::darc_bytes;

    fn u32_at(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }

    #[test]
    fn files_have_their_folders_in_the_path() {
        let b = darc_bytes(&[
            ("blyt/menu.bclyt", vec![1; 10]),
            ("timg/a.bclim", vec![2; 40]),
            ("timg/b.bclim", vec![3; 40]),
            ("top.bin", vec![4; 3]),
        ]);
        let list = files(&b).unwrap();
        let paths: Vec<&str> = list.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            ["blyt/menu.bclyt", "timg/a.bclim", "timg/b.bclim", "top.bin"]
        );
        assert_eq!(list[1].offset % 0x80, 0);
        assert_eq!(&b[list[2].offset..list[2].offset + 40], &[3u8; 40]);
    }

    #[test]
    fn replacing_keeps_everything_else() {
        let b = darc_bytes(&[("a.bclim", vec![1; 16]), ("b.bin", vec![2; 8])]);
        let list = files(&b).unwrap();
        let out = replace(&b, &list[0], &[9; 16]).unwrap();
        assert_eq!(files(&out).unwrap(), list);
        assert_eq!(&out[list[1].offset..list[1].offset + 8], &[2u8; 8]);
        assert!(replace(&b, &list[0], &[9; 15]).is_err());
    }

    #[test]
    fn broken_archives_are_errors() {
        let b = darc_bytes(&[("a.bin", vec![1; 16])]);
        assert!(files(b"darc").is_err());
        for cut in [8, 0x20, 0x30, b.len() - 4] {
            let _ = files(&b[..cut]);
        }
        let mut bad = b.clone();
        bad[0x1C + 8..0x1C + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(files(&bad).is_err());
    }

    #[test]
    fn a_file_can_grow_and_shrink_and_the_others_stay_whole() {
        let b = darc_bytes(&[
            ("msg/a.msbt", vec![1; 10]),
            ("msg/b.msbt", vec![2; 300]),
            ("timg/c.bclim", vec![3; 40]),
        ]);
        let list = files(&b).unwrap();
        let grown = resized(&b, &list[0], &[9; 500]).unwrap();
        let new = files(&grown).unwrap();
        assert_eq!(new[0].size, 500);
        assert_eq!(&grown[new[0].offset..new[0].offset + 500], &[9u8; 500][..]);
        assert_eq!(&grown[new[1].offset..new[1].offset + 300], &[2u8; 300][..]);
        assert_eq!(&grown[new[2].offset..new[2].offset + 40], &[3u8; 40][..]);
        assert_eq!(
            new[2].offset % 0x80,
            list[2].offset % 0x80,
            "alignment stays"
        );
        assert_eq!(
            u32_at(&grown, 0xC).unwrap() as usize,
            grown.len(),
            "its size"
        );
        let less = resized(&b, &list[1], &[8; 5]).unwrap();
        let new = files(&less).unwrap();
        assert_eq!(new[1].size, 5);
        assert_eq!(new[2].offset, list[2].offset);
        assert_eq!(less.len(), b.len());
    }

    #[test]
    fn growing_an_empty_file_leaves_its_empty_neighbour_empty() {
        let b = darc_bytes(&[
            ("e1.bin", vec![]),
            ("e2.bin", vec![]),
            ("z.bin", vec![7; 16]),
        ]);
        let list = files(&b).unwrap();
        let out = resized(&b, &list[0], &[9; 20]).unwrap();
        let now = files(&out).unwrap();
        assert_eq!(now[0].size, 20);
        assert_eq!(now[1].size, 0);
        assert_eq!(&out[now[2].offset..now[2].offset + 16], &[7u8; 16]);
    }

    #[test]
    fn going_up_and_down_uses_the_room_it_left() {
        let b = darc_bytes(&[("a.bin", vec![1; 300]), ("z.bin", vec![7; 16])]);
        let list = files(&b).unwrap();
        let mut now = resized(&b, &list[0], &[2; 600]).unwrap();
        let grown = now.len();
        for size in [300, 600, 300, 600] {
            let list = files(&now).unwrap();
            now = resized(&now, &list[0], &vec![2; size]).unwrap();
        }
        assert_eq!(now.len(), grown);
        let list = files(&now).unwrap();
        assert_eq!(list[0].size, 600);
        assert_eq!(&now[list[1].offset..list[1].offset + 16], &[7u8; 16]);
    }
}
