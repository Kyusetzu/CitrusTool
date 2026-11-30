//! CitrusTool-H3D: BCH files, the model and texture containers of the 3DS's H3D library. This
//! crate reads a BCH's header, its sections, its relocation table, its content header (the
//! slots and their items) and its textures. The layouts are the ones measured on the samples in
//! `docs/research/2026-11-30-bch-struct-survey.md`; what that survey leaves `raw` stays raw here.
//!
//! A BCH is bounded by its header: it may sit in front of bytes that are not its own (a tail),
//! and only its extent is read. Every offset and count is checked against that extent with
//! checked arithmetic, and counts are bounded by the bytes they need before anything is
//! allocated for them.

pub mod error;
pub mod header;
pub mod reloc;
pub mod sections;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod texture;

pub use error::H3dError;
pub use header::{Header, Span, head_count, header, header_len, is_bch};
pub use reloc::{Reloc, target};
pub use sections::{Bch, Entry, Section, Slot, Support, support};
pub use texture::{BchTexture, textures};

#[cfg(test)]
mod tests {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use super::*;
    use crate::testing;

    /// Counts what this thread allocates while [`peak_of`] watches: other tests run on other
    /// threads at the same time and must not count.
    struct Counting;

    thread_local! {
        static WATCH: Cell<bool> = const { Cell::new(false) };
        static NOW: Cell<usize> = const { Cell::new(0) };
        static PEAK: Cell<usize> = const { Cell::new(0) };
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = WATCH.try_with(|w| {
                if w.get() {
                    let now = NOW.with(Cell::get) + layout.size();
                    NOW.with(|n| n.set(now));
                    PEAK.with(|p| p.set(p.get().max(now)));
                }
            });
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            let _ = WATCH.try_with(|w| {
                if w.get() {
                    NOW.with(|n| n.set(n.get().saturating_sub(layout.size())));
                }
            });
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOC: Counting = Counting;

    /// The peak bytes this thread allocates while `f` runs.
    fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
        NOW.with(|n| n.set(0));
        PEAK.with(|p| p.set(0));
        WATCH.with(|w| w.set(true));
        let out = f();
        WATCH.with(|w| w.set(false));
        (out, PEAK.with(Cell::get))
    }

    const FORMATS: [(&str, u8); 7] = [
        ("etc1", 12),
        ("etc1a4", 13),
        ("rgba8", 0),
        ("rgb565", 3),
        ("l4", 10),
        ("a4", 11),
        ("hilo8", 6),
    ];

    fn fixture(compat: u8) -> Vec<u8> {
        testing::bch(compat, &[("tex", 32, 16, 12, 2), ("other", 8, 64, 0, 1)])
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn put_u32(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn header_branches_on_length() {
        for (compat, len) in [(0x07, 0x38), (0x21, 0x44), (0x22, 0x44)] {
            let b = fixture(compat);
            let h = header(&b).unwrap();
            assert_eq!((h.compat, h.len), (compat, len), "compat {compat:#x}");
            assert_eq!(h.main.offset, len);
            assert_eq!(h.extended.is_some(), compat >= 0x21, "compat {compat:#x}");
            assert_eq!(h.flags.is_some(), compat >= 0x21, "compat {compat:#x}");
            assert_eq!(h.extent() as usize, b.len());
        }
        assert!(is_bch(&fixture(0x22)));
        assert!(!is_bch(b"CGFX\xff\xfe"));
        // a compat value the samples do not have is refused
        let mut b = fixture(0x22);
        b[4] = 0x30;
        assert!(matches!(header(&b), Err(H3dError::Compat(0x30))));
    }

    #[test]
    fn a_bch_with_a_long_tail_reads_only_its_extent() {
        let mut b = fixture(0x22);
        let extent = b.len();
        b.extend(std::iter::repeat_n(0xAA, 1 << 20));
        let (bch, peak) = peak_of(|| Bch::parse(&b).unwrap());
        // the relocation table is read, and nothing of the tail
        assert!(peak > 0 && peak < 64 << 10, "{peak} bytes allocated");
        assert_eq!(bch.tail_len(), 1 << 20);
        assert_eq!(bch.body().len(), extent);
        assert_eq!(bch.header().extent() as usize, extent);
        assert!(!bch.relocs().is_empty());
    }

    #[test]
    fn a_relocation_outside_its_section_is_an_error() {
        for compat in [0x07, 0x21, 0x22] {
            let b = fixture(compat);
            let bch = Bch::parse(&b).unwrap();
            let h = bch.header().clone();
            // a texture item's name (main → strings) moved past the strings
            let name = bch
                .relocs()
                .iter()
                .rev()
                .find(|r| r.flag == 1)
                .copied()
                .unwrap();
            let at = (h.main.offset + name.position()) as usize;
            let mut bad = b.clone();
            put_u32(&mut bad, at, h.strings.len + 4);
            assert!(
                matches!(Bch::parse(&bad), Err(H3dError::Relocation { flag: 1, .. })),
                "compat {compat:#x}"
            );
            // a texture address (GPU → data) past the data
            let address = bch.relocs().iter().find(|r| r.flag >= 35).copied().unwrap();
            let at = (h.commands.offset + address.position()) as usize;
            let mut bad = b.clone();
            put_u32(&mut bad, at, h.data.len + 0x80);
            assert!(
                matches!(Bch::parse(&bad), Err(H3dError::Relocation { .. })),
                "compat {compat:#x}"
            );
            // an entry whose position lies past its source section
            let mut bad = b.clone();
            let first = h.reloc.offset as usize;
            let entry = u32_at(&bad, first);
            put_u32(&mut bad, first, (entry & !0x1FF_FFFF) | 0x1FF_FFFF);
            assert!(
                matches!(Bch::parse(&bad), Err(H3dError::Relocation { .. })),
                "compat {compat:#x}"
            );
        }
    }

    #[test]
    fn hostile_counts_fail_without_allocating() {
        let b = fixture(0x22);
        let main = header(&b).unwrap().main.offset as usize;
        // the texture slot claims 0xFFFFFFFF items
        let mut bad = b.clone();
        put_u32(&mut bad, main + 3 * 12 + 4, u32::MAX);
        let bch = Bch::parse(&bad).unwrap();
        let (r, peak) = peak_of(|| (bch.entries(Slot::Textures), textures(&bch)));
        assert!(r.0.is_err() && r.1.is_err());
        assert!(peak < 64 << 10, "{peak} bytes allocated");
        // a texture of 0xFFFF × 0xFFFF, and one of 32768 × 32768
        for dims in [u32::MAX, 0x8000_8000] {
            let bch = Bch::parse(&b).unwrap();
            let t = &textures(&bch).unwrap()[0];
            let at = dims_at(&b, &bch, t);
            let mut bad = b.clone();
            put_u32(&mut bad, at, dims);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| textures(&bch));
            assert!(r.is_err(), "{dims:#x}");
            assert!(peak < 64 << 10, "{peak} bytes allocated");
        }
    }

    /// Where the first texture's dimensions word (register 0x082 of unit 0) lies.
    fn dims_at(b: &[u8], bch: &Bch, t: &BchTexture) -> usize {
        let h = bch.header();
        let words = (h.commands.len / 4) as usize;
        let base = h.commands.offset as usize;
        (0..words.saturating_sub(1))
            .map(|i| base + i * 4)
            .find(|&at| {
                u32_at(b, at + 4) & 0xFFFF == 0x082
                    && u32_at(b, at) == (u32::from(t.width) << 16 | u32::from(t.height))
            })
            .unwrap()
    }

    #[test]
    fn a_relocated_file_parses_but_gives_no_items() {
        let mut b = fixture(0x22);
        // header flag bit 1: the loader has relocated it, so its words are addresses
        b[0x40] |= 2;
        let h = header(&b).unwrap();
        // a texture address as the loader writes it: no offset into the data
        let address = Bch::parse(&fixture(0x22))
            .unwrap()
            .relocs()
            .iter()
            .find(|r| r.flag == 37)
            .copied()
            .unwrap();
        put_u32(
            &mut b,
            (h.commands.offset + address.position()) as usize,
            0x1F80_0000,
        );
        let bch = Bch::parse(&b).unwrap();
        assert!(bch.header().relocated());
        assert!(bch.entries(Slot::Textures).is_err());
        assert!(textures(&bch).is_err());
    }

    /// Rewrites relocation entry `index` to `flag`, keeping its position.
    fn set_flag(b: &mut [u8], index: usize, flag: u32) {
        let at = header(b).unwrap().reloc.offset as usize + index * 4;
        let entry = u32_at(b, at);
        put_u32(b, at, flag << 25 | (entry & 0x1FF_FFFF));
    }

    /// The first pointer-table entry (main → main) and where its word lies.
    fn first_pointer(b: &[u8]) -> (usize, usize) {
        let bch = Bch::parse(b).unwrap();
        // past the content header: the first pointer-table word, before any GPU entry
        let index = bch
            .relocs()
            .iter()
            .position(|r| r.flag == 0 && r.position() >= 15 * 12)
            .unwrap();
        let at = (bch.header().main.offset + bch.relocs()[index].position()) as usize;
        (index, at)
    }

    #[test]
    fn a_flag_4_offset_reads_from_the_data() {
        let b = fixture(0x22);
        let data = header(&b).unwrap().data;
        let (index, at) = first_pointer(&b);
        let mut ok = b.clone();
        set_flag(&mut ok, index, 4);
        put_u32(&mut ok, at, data.len - 4);
        if let Err(e) = Bch::parse(&ok) {
            panic!("{e}");
        }
        put_u32(&mut ok, at, data.len);
        assert!(matches!(
            Bch::parse(&ok),
            Err(H3dError::Relocation { flag: 4, .. })
        ));
    }

    #[test]
    fn a_flag_4_offset_past_an_empty_data_is_an_error_not_a_panic() {
        // the data empty at the relocation offset, its bytes as extended data before it
        let mut b = fixture(0x22);
        let h = header(&b).unwrap();
        put_u32(&mut b, 0x18, h.data.offset);
        put_u32(&mut b, 0x30, h.data.len - 0x80);
        put_u32(&mut b, 0x14, h.reloc.offset);
        put_u32(&mut b, 0x2C, 0);
        let (index, _) = first_pointer(&fixture(0x22));
        set_flag(&mut b, index, 4);
        assert!(matches!(
            Bch::parse(&b),
            Err(H3dError::Relocation { flag: 4, .. })
        ));
    }

    #[test]
    fn a_long_name_is_refused_without_allocating() {
        let long = "n".repeat(1 << 20);
        let b = testing::bch(0x22, &[(long.as_str(), 8, 8, 10, 1)]);
        let bch = Bch::parse(&b).unwrap();
        let (r, peak) = peak_of(|| {
            (
                bch.entries(Slot::Textures).is_err(),
                textures(&bch).is_err(),
            )
        });
        assert_eq!(r, (true, true));
        assert!(peak < 64 << 10, "{peak} bytes allocated");
        // a name of 1 KiB is still read
        let name = "n".repeat(1024);
        let b = testing::bch(0x22, &[(name.as_str(), 8, 8, 10, 1)]);
        assert_eq!(textures(&Bch::parse(&b).unwrap()).unwrap()[0].name, name);
    }

    #[test]
    fn names_shared_by_many_entries_stay_within_a_budget() {
        let long = "n".repeat(1000);
        let names: Vec<String> = (0..2000).map(|i| format!("t{i}")).collect();
        let mut specs = vec![(long.as_str(), 8, 8, 10, 1)];
        specs.extend(names.iter().map(|n| (n.as_str(), 8u16, 8u16, 10u8, 1u8)));
        let mut b = testing::bch(0x22, &specs);
        // every node of the texture slot's name tree names the long one
        let main = header(&b).unwrap().main.offset as usize;
        let tree = main + u32_at(&b, main + 3 * 12 + 8) as usize;
        for i in 1..=specs.len() {
            put_u32(&mut b, tree + i * 12 + 8, 0);
        }
        let bch = Bch::parse(&b).unwrap();
        let (r, peak) = peak_of(|| bch.entries(Slot::Textures).is_err());
        assert!(r, "2 MB of names from a file of {} bytes", b.len());
        // names up to the file's size, and the entries' list
        assert!(peak < 2 * b.len(), "{peak} bytes allocated");
    }

    #[test]
    fn a_command_list_shared_by_many_items_is_read_once() {
        let names: Vec<String> = (0..200).map(|i| format!("t{i}")).collect();
        let specs: Vec<_> = names
            .iter()
            .map(|n| (n.as_str(), 8u16, 8u16, 10u8, 1u8))
            .collect();
        let mut b = testing::bch(0x22, &specs);
        // every pointer of the texture slot names the first item
        let main = header(&b).unwrap().main.offset as usize;
        let table = main + u32_at(&b, main + 3 * 12) as usize;
        let first = u32_at(&b, table);
        for i in 0..specs.len() {
            put_u32(&mut b, table + i * 4, first);
        }
        let bch = Bch::parse(&b).unwrap();
        let before = texture::commands_read();
        assert_eq!(textures(&bch).unwrap().len(), 200);
        let read = texture::commands_read() - before;
        assert!(read <= 4, "{read} commands read for one list of 4");
    }

    #[test]
    fn a_14_entry_content_header_reads() {
        for compat in [0x07, 0x21, 0x22] {
            let b = testing::bch_with(compat, 14, &[("a", 16, 8, 3, 2), ("b", 8, 8, 13, 1)]);
            let bch = Bch::parse(&b).unwrap();
            assert_eq!(bch.slot_count(), 14);
            assert_eq!(u32_at(&b, bch.header().main.offset as usize + 8), 0xA8);
            assert!(bch.entries(Slot::Raw(14)).unwrap().is_empty());
            assert!(bch.entries(Slot::Raw(13)).unwrap().is_empty());
            let names: Vec<_> = textures(&bch)
                .unwrap()
                .into_iter()
                .map(|t| t.name)
                .collect();
            assert_eq!(names, ["a", "b"]);
        }
        // 13 or 16 entries are no content header the samples have
        let b = testing::bch_with(0x22, 13, &[("a", 8, 8, 3, 1)]);
        assert!(Bch::parse(&b).is_err());
    }

    /// Every word of the fixtures set to edge values and to values of a fixed-seed generator:
    /// reading never panics.
    #[test]
    fn word_fuzz_never_panics() {
        let fixtures = [
            fixture(0x07),
            fixture(0x21),
            fixture(0x22),
            testing::bch_with(0x22, 14, &[("a", 16, 8, 3, 2)]),
        ];
        let mut x = 0x9E37_79B9u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        let mut runs = 0;
        for b in &fixtures {
            for at in (0..b.len() - 3).step_by(4) {
                let word = u32_at(b, at);
                let values = [
                    0,
                    1,
                    u32::MAX,
                    0x8000_0000,
                    0x7FFF_FFFF,
                    0x10000,
                    word.wrapping_add(4),
                    word.wrapping_sub(4),
                    next(),
                    next() & 0xFFFF,
                ];
                for v in values {
                    let mut bad = b.clone();
                    put_u32(&mut bad, at, v);
                    if let Ok(bch) = Bch::parse(&bad) {
                        for i in 0..16 {
                            let slot = [
                                Slot::Models,
                                Slot::Materials,
                                Slot::Shaders,
                                Slot::Textures,
                                Slot::Luts,
                            ]
                            .get(i)
                            .copied()
                            .unwrap_or(Slot::Raw(i as u8));
                            let _ = bch.entries(slot);
                        }
                        let _ = textures(&bch);
                    }
                    runs += 1;
                }
            }
        }
        assert!(runs > 1000, "{runs}");
    }

    #[test]
    fn every_prefix_of_a_bch_fails_cleanly() {
        for compat in [0x07, 0x21, 0x22] {
            let b = fixture(compat);
            for n in 0..b.len() {
                let r = Bch::parse(&b[..n]).and_then(|bch| textures(&bch).map(|_| ()));
                assert!(r.is_err(), "compat {compat:#x}, {n} bytes");
            }
            assert!(Bch::parse(&b).is_ok());
        }
    }

    #[test]
    fn textures_round_trip_through_the_fixture() {
        for compat in [0x07, 0x21, 0x22] {
            let specs: Vec<(&str, u16, u16, u8, u8)> = FORMATS
                .iter()
                .enumerate()
                .map(|(i, &(name, format))| {
                    (name, 8 << (i % 3), 8 << (i % 4), format, 1 + (i % 3) as u8)
                })
                .collect();
            let b = testing::bch(compat, &specs);
            let bch = Bch::parse(&b).unwrap();
            assert_eq!(support(compat, Slot::Textures), Support::Read);
            let entries = bch.entries(Slot::Textures).unwrap();
            let list = textures(&bch).unwrap();
            assert_eq!(list.len(), specs.len());
            assert_eq!(entries.len(), specs.len());
            for ((t, e), &(name, w, h, format, levels)) in list.iter().zip(&entries).zip(&specs) {
                assert_eq!(
                    (t.name.as_str(), t.width, t.height, t.format, t.levels),
                    (name, w, h, format, levels),
                    "compat {compat:#x}"
                );
                assert_eq!(e.name, name);
                let data = bch.header().data;
                assert!(t.offset >= data.offset && t.offset + t.size <= data.offset + data.len);
                assert_eq!(t.size, testing::size_of(w, h, format, levels));
            }
            // nothing else is in the fixture
            assert!(bch.entries(Slot::Models).unwrap().is_empty());
            assert!(bch.entries(Slot::Raw(14)).unwrap().is_empty());
        }
    }
}
