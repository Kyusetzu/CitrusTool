//! CitrusTool-H3D: BCH files, the model and texture containers of the 3DS's H3D library. This
//! crate reads a BCH's header, its sections, its relocation table, its content header (the
//! slots and their items) and its textures. The layouts are the ones measured on the samples in
//! the BCH structure survey; what that survey leaves `raw` stays raw here.
//! Models, materials, the skeleton, lookup tables, lights, fog, shader items and the skeletal,
//! material and visibility animations are read where the gate table of surveys B and C proves
//! them ([`support`]): all of them in 0x22, fewer in 0x21, 0x07, 0x08, 0x20 and 0x04. Cameras,
//! the scene slot and slots 11–13 stay unread.
//!
//! A BCH is bounded by its header: it may sit in front of bytes that are not its own (a tail),
//! and only its extent is read. Every offset and count is checked against that extent with
//! checked arithmetic, and counts are bounded by the bytes they need before anything is
//! allocated for them.

pub mod anim;
pub mod anim_write;
pub mod command;
pub mod error;
pub mod fog;
pub mod header;
mod items;
pub mod light;
pub mod lut;
pub mod material;
pub mod model;
pub mod reloc;
pub mod sections;
pub mod shader;
pub mod skeleton;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod texture;
pub mod write;

pub use anim::{
    Channel, H3dAnimation, H3dBaked, H3dCurve, H3dElement, H3dKey, H3dSegment, H3dShown, H3dValue,
    Part, Track, animations,
};
pub use anim_write::{AnimEdited, AnimPatch, KeyEdit, KeyNote};
pub use command::{CommandWord, command_words, uniform_words};
pub use error::H3dError;

/// One item of a slot by its name, read or failed by itself.
pub type Named<T> = (String, Result<T, H3dError>);
pub use fog::{H3dFog, fogs};
pub use header::{Header, Span, head_count, head_slots, header, header_len, is_bch, stated_extent};
pub use light::{H3dLight, lights};
pub use lut::{H3dLut, luts};
pub use material::{H3dCoord, H3dFragmentLight, H3dMaterial, H3dParams, H3dStage};
pub use model::{
    H3dAttribute, H3dBox, H3dDraw, H3dDrawPlace, H3dMesh, H3dMeshPlaces, H3dModel, H3dSubmesh,
    H3dSubmeshPlaces, H3dVertexLayout, models, vertex_layout,
};
pub use reloc::{Reloc, target};
pub use sections::{Bch, Entry, Section, Slot, Support, support};
pub use shader::{H3dShader, shaders};
pub use skeleton::H3dBone;
pub use texture::{BchTexture, NamedTexture, textures};
pub use write::{BchPatch, RelocCheck, reloc_check};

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

    /// The items of a slot, the first that fails failing them all: the tests' view.
    fn all<T>(r: Result<Vec<Named<T>>, H3dError>) -> Result<Vec<T>, H3dError> {
        r?.into_iter().map(|(_, t)| t).collect()
    }

    fn textures(bch: &Bch) -> Result<Vec<BchTexture>, H3dError> {
        all(super::textures(bch))
    }

    fn lights(bch: &Bch) -> Result<Vec<H3dLight>, H3dError> {
        all(super::lights(bch))
    }

    fn fogs(bch: &Bch) -> Result<Vec<H3dFog>, H3dError> {
        all(super::fogs(bch))
    }

    fn shaders(bch: &Bch) -> Result<Vec<H3dShader>, H3dError> {
        all(super::shaders(bch))
    }

    fn luts(bch: &Bch) -> Result<Vec<(String, H3dLut)>, H3dError> {
        Ok(all(super::luts(bch))?.into_iter().flatten().collect())
    }

    /// The first relocation of `b` that fails its check; the file still parses.
    fn broken(b: &[u8]) -> Option<H3dError> {
        let bch = Bch::parse(b).unwrap();
        bch.broken().first().map(|&(i, r)| bch.why(i, r))
    }

    fn put_u32(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn the_extent_is_told_by_the_head_alone() {
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21, 0x22] {
            let b = fixture(compat);
            let extent = header(&b).unwrap().extent();
            let len = header_len(compat).unwrap() as usize;
            assert_eq!(stated_extent(&b[..len]), Some(extent), "{compat:#x}");
            assert_eq!(stated_extent(&b[..len - 1]), None, "{compat:#x}");
        }
        assert_eq!(stated_extent(b"CGFX"), None);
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
                matches!(broken(&bad), Some(H3dError::Relocation { flag: 1, .. })),
                "compat {compat:#x}"
            );
            // a texture address (GPU → data) past the data
            let address = bch.relocs().iter().find(|r| r.flag >= 35).copied().unwrap();
            let at = (h.commands.offset + address.position()) as usize;
            let mut bad = b.clone();
            put_u32(&mut bad, at, h.data.len + 0x80);
            assert!(
                matches!(broken(&bad), Some(H3dError::Relocation { .. })),
                "compat {compat:#x}"
            );
            // only the texture whose address it is fails, by it
            let t = super::textures(&Bch::parse(&bad).unwrap()).unwrap();
            let failed: Vec<bool> = t
                .iter()
                .map(|(_, x)| matches!(x, Err(H3dError::Relocation { .. })))
                .collect();
            assert_eq!(
                failed.iter().filter(|f| **f).count(),
                1,
                "compat {compat:#x}"
            );
            assert!(t.iter().filter(|(_, x)| x.is_ok()).count() == t.len() - 1);
            // an entry whose position lies past its source section
            let mut bad = b.clone();
            let first = h.reloc.offset as usize;
            let entry = u32_at(&bad, first);
            put_u32(&mut bad, first, (entry & !0x1FF_FFFF) | 0x1FF_FFFF);
            assert!(
                matches!(broken(&bad), Some(H3dError::Relocation { .. })),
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
        // a model's bone count, mesh count and an index count (the vertex count follows from
        // the indices) of 0xFFFFFFFF
        let b = testing::bch_model();
        let item = model_item(&b, 0);
        let index_count = command_value(&b, 0x228);
        for at in [item + 116, item + 68, index_count] {
            let mut bad = b.clone();
            put_u32(&mut bad, at, u32::MAX);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| models(&bch).map(|m| m.into_iter().all(|m| m.is_err())));
            assert_eq!(r, Ok(true), "{at:#x}");
            assert!(peak < 64 << 10, "{peak} bytes allocated");
        }
    }

    /// Where item `i` of content-header slot `slot` lies in the file.
    fn slot_item(b: &[u8], slot: usize, i: usize) -> usize {
        let main = header(b).unwrap().main.offset as usize;
        let table = u32_at(b, main + slot * 12) as usize;
        main + u32_at(b, main + table + 4 * i) as usize
    }

    /// `b` with entry `i` of slot `slot` moved to the last word of main, where no item fits.
    use testing::break_item;

    #[test]
    fn one_bad_item_fails_only_itself() {
        fn ok<T>(r: &[Named<T>]) -> Vec<bool> {
            r.iter().map(|(_, x)| x.is_ok()).collect()
        }
        fn unit<T>(v: Vec<Named<T>>) -> Vec<Named<()>> {
            v.into_iter().map(|(n, x)| (n, x.map(|_| ()))).collect()
        }
        let lit = break_item(&testing::bch_lit(), 5, 1);
        let bch = Bch::parse(&lit).unwrap();
        let l = unit(super::lights(&bch).unwrap());
        assert_eq!(ok(&l), [true, false, true, true]);
        assert_eq!(l[1].0, "sun");
        // the same for one texture, fog, shader and lookup table
        let tex = break_item(&fixture(0x22), 3, 0);
        let bch = Bch::parse(&tex).unwrap();
        assert_eq!(ok(&unit(super::textures(&bch).unwrap())), [false, true]);
        for (slot, n) in [(7, 1), (2, 1)] {
            let b = break_item(&testing::bch_lit(), slot, 0);
            let bch = Bch::parse(&b).unwrap();
            let r = if slot == 7 {
                unit(super::fogs(&bch).unwrap())
            } else {
                unit(super::shaders(&bch).unwrap())
            };
            assert_eq!(ok(&r), vec![false; n], "slot {slot}");
        }
        let b = break_item(&testing::bch_model(), 4, 0);
        let bch = Bch::parse(&b).unwrap();
        assert!(ok(&unit(super::luts(&bch).unwrap())).iter().all(|x| !x));
    }

    #[test]
    fn many_broken_relocations_allocate_with_the_table_only() {
        // 2^20 more entries, all naming the first pointer word, made to point past main
        let n = 1usize << 20;
        let b = fixture(0x22);
        let (index, at) = first_pointer(&b);
        let h = header(&b).unwrap();
        let entry = u32_at(&b, (h.reloc.offset as usize) + 4 * index);
        let grow = |b: &[u8]| {
            let mut out = b.to_vec();
            for _ in 0..n {
                out.extend(entry.to_le_bytes());
            }
            put_u32(&mut out, 0x34, h.reloc.len + 4 * n as u32);
            out
        };
        let good = grow(&b);
        let mut bad = b.clone();
        put_u32(&mut bad, at, h.main.len + 0x100);
        let bad = grow(&bad);
        let (g, good_peak) = peak_of(|| Bch::parse(&good).map(|b| items::Ctx::new(&b).body.len()));
        let (r, peak) = peak_of(|| Bch::parse(&bad).map(|b| items::Ctx::new(&b).body.len()));
        assert!(g.is_ok() && r.is_ok());
        assert!(
            peak < 3 * good_peak,
            "{peak} bytes for broken entries, {good_peak} for good ones"
        );
    }

    #[test]
    fn a_shared_bad_texture_item_keeps_its_own_error() {
        // both entries name the first item, broken: the second fails as the first does
        let mut b = fixture(0x22);
        let main = header(&b).unwrap().main.offset as usize;
        let table = main + u32_at(&b, main + 3 * 12) as usize;
        let first = u32_at(&b, table);
        put_u32(&mut b, table + 4, first);
        // a level count the command list does not say
        b[main + first as usize + 25] = 7;
        let t = super::textures(&Bch::parse(&b).unwrap()).unwrap();
        let (a, c) = (t[0].1.as_ref().unwrap_err(), t[1].1.as_ref().unwrap_err());
        assert_eq!(a, c);
    }

    #[test]
    fn a_bad_relocation_fails_only_what_it_points_into() {
        // the first texture pointer's relocation made to point past main
        let b = fixture(0x22);
        let (index, at) = first_pointer(&b);
        let mut bad = b.clone();
        let len = header(&b).unwrap().main.len;
        put_u32(&mut bad, at, len + 0x100);
        let bch = Bch::parse(&bad).unwrap();
        assert!(matches!(bch.broken(), [(i, r)] if *i as usize == index && r.flag == 0));
        assert!(matches!(
            bch.why(index as u32, bch.broken()[0].1),
            H3dError::Relocation { flag: 0, .. }
        ));
        assert_eq!(
            bch.relocs().len(),
            Bch::parse(&b).unwrap().relocs().len() - 1
        );
        // the item it points into fails, the other texture still reads
        let t = super::textures(&bch).unwrap();
        assert!(t[0].1.is_err());
        assert_eq!(t[1].1.as_ref().unwrap().name, "other");
        // a name word of the fourth light: that light fails, by its relocation
        let lit = testing::bch_lit();
        let h = header(&lit).unwrap();
        let word = slot_item(&lit, 5, 3) + 92;
        let mut bad = lit.clone();
        put_u32(&mut bad, word, h.strings.len + 8);
        let bch = Bch::parse(&bad).unwrap();
        assert!(matches!(bch.broken(), [(_, r)]
            if r.flag == 1 && r.position() as usize == word - h.main.offset as usize));
        let l = super::lights(&bch).unwrap();
        let e = l[3].1.as_ref().unwrap_err();
        assert!(matches!(e, H3dError::Relocation { flag: 1, .. }), "{e}");
        assert!(l[..3].iter().all(|(_, l)| l.is_ok()));
    }

    #[test]
    fn lights_fog_and_shaders_read_back() {
        let b = testing::bch_lit();
        let bch = Bch::parse(&b).unwrap();
        for slot in [Slot::Raw(5), Slot::Raw(7), Slot::Shaders] {
            assert_eq!(support(0x22, slot), Support::Read);
        }
        // 0x21's lights pass the survey (§13.5); it has no fog items to prove a layout
        assert_eq!(support(0x21, Slot::Raw(5)), Support::Read);
        assert_eq!(support(0x21, Slot::Raw(7)), Support::NotReadYet);
        assert_eq!(support(0x21, Slot::Shaders), Support::Read);
        // cameras and the scene stay unread
        assert_eq!(support(0x22, Slot::Raw(6)), Support::NotReadYet);
        assert_eq!(support(0x22, Slot::Raw(14)), Support::NotReadYet);
        let l = lights(&bch).unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!((l[0].name.as_str(), l[0].kind), ("ambient", 2));
        assert_eq!(l[0].colors, [0xFF40_6080]);
        assert_eq!(l[0].direction, None);
        assert_eq!((l[1].name.as_str(), l[1].kind), ("sun", 9));
        assert_eq!(
            l[1].colors,
            [0xFF00_0000, 0xFFFF_FFFF, 0xFF80_8080, 0xFF00_0000]
        );
        assert_eq!(l[1].direction, Some([0.0, -1.0, 0.0]));
        // no attenuation names without flag bit 1
        assert_eq!(
            (l[1].distance, &l[1].distance_tables),
            (Some((0.0, 0.0)), &None)
        );
        assert!(l[1].on() && !l[1].has_attenuation() && l[3].has_attenuation());
        assert!(!l[2].on());
        assert_eq!(l[3].position, [1.0, 2.0, 3.0]);
        assert_eq!(l[3].distance, Some((25.0, 60.0)));
        assert_eq!(
            l[3].distance_tables,
            Some(("da_in".to_string(), "da_out".to_string()))
        );
        assert_eq!(
            l[3].spot_tables,
            Some(("spot_in".to_string(), "spot_out".to_string()))
        );
        let f = fogs(&bch).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].name.as_str(), f[0].kind, f[0].flags), ("mist", 1, 0));
        assert_eq!(f[0].color, [0xFF, 0xFF, 0xFF, 0]);
        assert_eq!((f[0].start, f[0].end, f[0].density), (1000.0, 5000.0, 1.0));
        let sh = shaders(&bch).unwrap();
        assert_eq!(sh.len(), 1);
        assert_eq!(sh[0].name, "main_shader");
        assert_eq!((sh[0].vertex, sh[0].geometry), (0, None));
        assert_eq!(&b[sh[0].dvlb.start..sh[0].dvlb.start + 4], b"DVLB");
        assert!(sh[0].dvlb.end <= bch.body().len());
        // a file without them has none
        let none = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        let bch = Bch::parse(&none).unwrap();
        assert!(lights(&bch).unwrap().is_empty());
        assert!(fogs(&bch).unwrap().is_empty());
        assert!(shaders(&bch).unwrap().is_empty());
        // 0x21 reads its lights as 0x22 does; its fog is refused, not guessed
        let b21 = testing::scene(0x21, 15, &[], &testing::lit_scene());
        let bch21 = Bch::parse(&b21).unwrap();
        let b22 = testing::scene(0x22, 15, &[], &testing::lit_scene());
        assert_eq!(
            lights(&bch21).unwrap(),
            lights(&Bch::parse(&b22).unwrap()).unwrap()
        );
        assert!(matches!(fogs(&bch21), Err(H3dError::NotReadYet { .. })));
        assert_eq!(shaders(&bch21).unwrap().len(), 1);
    }

    #[test]
    fn hostile_light_fog_and_shader_words_fail_without_allocating() {
        let b = testing::bch_lit();
        let main = header(&b).unwrap().main.offset as usize;
        // a count of 0xFFFFFFFF in each slot
        for slot in [2, 5, 7] {
            let mut bad = b.clone();
            put_u32(&mut bad, main + slot * 12 + 4, u32::MAX);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| (lights(&bch), fogs(&bch), shaders(&bch)));
            let failed = match slot {
                5 => r.0.is_err(),
                7 => r.1.is_err(),
                _ => r.2.is_err(),
            };
            assert!(failed, "slot {slot}");
            assert!(peak < 64 << 10, "slot {slot}: {peak} bytes allocated");
        }
        // an item cut short by the end of main fails; it does not read on
        let bch = Bch::parse(&b).unwrap();
        let near_end = bch.section(Section::Main).len() as u32 - 8;
        for slot in [2, 5, 7] {
            let mut bad = b.clone();
            let table = u32_at(&b, main + slot * 12) as usize;
            put_u32(&mut bad, main + table, near_end);
            let bch = Bch::parse(&bad).unwrap();
            let r = match slot {
                5 => lights(&bch).map(drop),
                7 => fogs(&bch).map(drop),
                _ => shaders(&bch).map(drop),
            };
            assert!(r.is_err(), "slot {slot}");
        }
        // a shader whose offset is not on a DVLB
        let mut bad = b.clone();
        let item = slot_item(&b, 2, 0);
        put_u32(&mut bad, item, 0);
        let bch = Bch::parse(&bad).unwrap();
        assert!(shaders(&bch).is_err());
    }

    #[test]
    fn a_light_or_fog_shared_by_two_pointers_is_refused() {
        let b = testing::bch_lit();
        let main = header(&b).unwrap().main.offset as usize;
        for slot in [5, 7] {
            // two entries naming one item: one fog needs a second entry, so copy the table
            let table = u32_at(&b, main + slot * 12) as usize;
            let mut bad = b.clone();
            if slot == 5 {
                let first = u32_at(&b, main + table);
                put_u32(&mut bad, main + table + 4, first);
                let bch = Bch::parse(&bad).unwrap();
                assert!(lights(&bch).is_err());
            }
        }
    }

    /// Where model `i`'s item lies in the file.
    fn model_item(b: &[u8], i: usize) -> usize {
        let main = header(b).unwrap().main.offset as usize;
        let table = u32_at(b, main) as usize;
        main + u32_at(b, main + table + 4 * i) as usize
    }

    /// Where the value of the first command that writes `register` lies in the file.
    fn command_value(b: &[u8], register: u32) -> usize {
        let h = header(b).unwrap();
        let base = h.commands.offset as usize;
        (0..(h.commands.len / 4) as usize - 1)
            .map(|i| base + i * 4)
            .find(|&at| u32_at(b, at + 4) & 0xFFFF == register && u32_at(b, at + 4) >> 16 == 0xF)
            .unwrap()
    }

    #[test]
    fn a_model_fixture_reads_back() {
        let b = testing::bch_model();
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(support(0x22, Slot::Models), Support::Read);
        let list = models(&bch).unwrap();
        assert_eq!(list.len(), 1);
        let m = list[0].as_ref().unwrap();
        assert_eq!(m.name, "thing");
        assert_eq!(m.visibility, ["body", "arm"]);
        // meshes, their vertices (from the highest index) and their submeshes
        assert_eq!(m.meshes.len(), 2);
        let (rigid, smooth) = (&m.meshes[0], &m.meshes[1]);
        assert_eq!((rigid.vertices, smooth.vertices), (3, 4));
        assert_eq!((rigid.layer, smooth.layer), (0, 1));
        assert_eq!((rigid.visibility, smooth.visibility), (1, 0));
        let sub = &rigid.submeshes[0];
        assert_eq!((sub.skinning, sub.bones.as_slice()), (2, [1u16].as_slice()));
        assert_eq!(sub.draws.len(), 1);
        assert_eq!(
            (sub.draws[0].mode, sub.draws[0].indices.as_slice()),
            (0, [0, 1, 2].as_slice())
        );
        let draw = &smooth.submeshes[0].draws[0];
        assert_eq!(
            (draw.mode, draw.indices.as_slice()),
            (1, [0, 1, 3, 2].as_slice())
        );
        // the vertex layout: positions in v0, scaled by W7, offset by (W3, W2, W1)
        let layout = &smooth.layout;
        assert_eq!(layout.uniforms[7], 0.5);
        assert_eq!(
            [layout.uniforms[3], layout.uniforms[2], layout.uniforms[1]],
            [0.0, 0.0, 1.0]
        );
        let position = layout.attribute(0).unwrap();
        assert_eq!(
            layout.get(bch.body(), position, 2),
            Some([4.0, 4.0, 0.0, 0.0])
        );
        let color = layout.attribute(3).unwrap();
        assert_eq!(
            layout.get(bch.body(), color, 3),
            Some([0.25, 0.5, 0.75, 1.0])
        );
        let weight = layout.attribute(8).unwrap();
        assert_eq!(
            layout.get(bch.body(), weight, 0),
            Some([50.0, 50.0, 0.0, 0.0])
        );
        // the material: names, colours and combiner stage 0
        let mat = &m.materials[0];
        assert_eq!(mat.name, "skin");
        assert_eq!(mat.textures[0].as_deref(), Some("tex"));
        let params = mat.params.as_ref().unwrap();
        assert_eq!(params.name, "skin");
        assert_eq!(params.colors.unwrap()[2], 0xFF80_4020);
        let stage = &params.stages[0];
        assert_eq!((stage.sources, stage.combine), (0x0003_0003, 0x0001_0001));
        assert_eq!(stage.constant, 0xFF00_FF00);
        assert_eq!(mat.register(0x104), Some(1 | 6 << 4 | 0x20 << 8));
        assert_eq!(mat.unit_register(0x083), Some(2 | 3 << 12));
        assert_eq!(params.lut_sets[0].as_deref(), Some("LutSet"));
        assert_eq!(params.lut_samplers[0].as_deref(), Some("glow"));
        // the skeleton
        let names: Vec<_> = m.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["root", "arm"]);
        assert_eq!((m.bones[0].parent, m.bones[1].parent), (None, Some(0)));
        assert_eq!(m.bones[1].translation, [0.0, 2.0, 0.0]);
        assert_eq!(m.bones[1].inverse[1][3], -2.0);
        // the lookup table
        let tables = luts(&bch).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "LutSet/glow");
        assert_eq!(tables[0].1.words.len(), 256);
        assert_eq!(tables[0].1.words[255], 4095);
        // 0x20's lookup tables are not read (the samples have none)
        let b = testing::scene(0x20, 15, &[("tex", 8, 8, 0, 1)], &testing::model_scene());
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(
            luts(&bch).unwrap_err(),
            H3dError::NotReadYet {
                compat: 0x20,
                slot: Slot::Luts
            }
        );
    }

    #[test]
    fn a_data_offset_in_main_does_not_bound_a_vertex_buffer() {
        // a main word (model +104, raw) relocated with flag 7 to an offset inside the first
        // vertex buffer: only the GPU's addresses bound the buffers, as the survey measured
        let mut b = testing::bch_model();
        let h = header(&b).unwrap();
        let buffer = u32_at(&b, command_value(&b, 0x203));
        let at = model_item(&b, 0) + 104;
        put_u32(&mut b, at, buffer + 4);
        let position = (at as u32 - h.main.offset) / 4;
        b.extend((7u32 << 25 | position).to_le_bytes());
        put_u32(&mut b, 0x34, h.reloc.len + 4);
        let bch = Bch::parse(&b).unwrap();
        let list = models(&bch).unwrap();
        assert!(list[0].is_ok(), "{:?}", list[0]);
    }

    /// The scene of [`testing::model_scene`] with a second model "other" of its own material.
    fn two_models() -> Vec<u8> {
        let mut scene = testing::model_scene();
        let mut second = scene.models[0].clone();
        second.name = "other".into();
        second.materials[0].name = "skin2".into();
        scene.models.push(second);
        testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene)
    }

    #[test]
    fn an_item_shared_by_two_parents_is_refused() {
        // the second model names the first one's model materials and bones
        let b = two_models();
        for field in [52, 112] {
            let mut bad = b.clone();
            let first = u32_at(&b, model_item(&b, 0) + field);
            put_u32(&mut bad, model_item(&b, 1) + field, first);
            let bch = Bch::parse(&bad).unwrap();
            let list = models(&bch).unwrap();
            assert!(list[0].is_ok(), "+{field}");
            assert!(
                matches!(&list[1], Err(H3dError::Format { why, .. }) if why.contains("shared")),
                "+{field}: {:?}",
                list[1]
            );
        }
        // two lookup tables on one sampler array
        let mut scene = testing::model_scene();
        let mut second = scene.luts[0].clone();
        second.name = "Other".into();
        scene.luts.push(second);
        let b = testing::scene(0x22, 15, &[], &scene);
        let main = header(&b).unwrap().main.offset as usize;
        let table = u32_at(&b, main + 4 * 12) as usize;
        let items = [0, 1].map(|i| main + u32_at(&b, main + table + 4 * i) as usize);
        let mut bad = b.clone();
        put_u32(&mut bad, items[1], u32_at(&b, items[0]));
        assert!(luts(&Bch::parse(&b).unwrap()).is_ok());
        assert!(luts(&Bch::parse(&bad).unwrap()).is_err());
    }

    #[test]
    fn raw_fields_are_kept_raw() {
        let b = testing::bch_model();
        let bch = Bch::parse(&b).unwrap();
        let m = models(&bch).unwrap().remove(0).unwrap();
        let mat = &m.materials[0];
        let offsets: Vec<u32> = mat.item_raw.iter().map(|&(o, _)| o).collect();
        assert_eq!(offsets, [4, 8, 12]);
        let offsets: Vec<u32> = mat.records_raw.iter().map(|&(o, _)| o).collect();
        assert_eq!(offsets, [0, 4, 8, 16, 20, 24, 32, 36, 40]);
        let offsets: Vec<u32> = m.meshes[0].raw.iter().map(|&(o, _)| o).collect();
        assert_eq!(offsets, [2, 6, 24, 28, 48, 52]);
    }

    #[test]
    fn a_mesh_gives_its_box() {
        let b = testing::bch_model();
        let bch = Bch::parse(&b).unwrap();
        let m = models(&bch).unwrap().remove(0).unwrap();
        let rigid = m.meshes[0].bounds.unwrap();
        // the fixture's box: around the scaled positions, axes the identity
        assert_eq!(rigid.center, [0.5, 0.5, 0.0]);
        assert_eq!(rigid.size, [1.0, 1.0, 0.0]);
        assert_eq!(rigid.excess([1.0, 0.0, 0.0]), 0.0);
        assert!(rigid.excess([2.0, 0.0, 0.0]) > 0.4);
    }

    #[test]
    fn a_mesh_gives_the_places_a_writer_patches() {
        for compat in [0x04u8, 0x07, 0x08, 0x20, 0x21, 0x22] {
            let b = testing::scene(compat, 15, &[("tex", 8, 8, 0, 1)], &testing::model_scene());
            let bch = Bch::parse(&b).unwrap();
            let m = models(&bch).unwrap().remove(0).unwrap();
            let main = bch.span(Section::Main).offset as usize;
            let commands = bch.span(Section::Commands).offset as usize;
            let data = bch.span(Section::Data).offset;
            let item = model_item(&b, 0);
            for (i, mesh) in m.meshes.iter().enumerate() {
                let p = &mesh.places;
                assert_eq!(
                    main + p.at as usize,
                    main + u32_at(&b, item + 64) as usize + 56 * i,
                    "{compat:#x}"
                );
                let at = main + p.at as usize;
                assert_eq!(p.list, (u32_at(&b, at + 8), u32_at(&b, at + 12)));
                let (section, offset) = p.buffer.unwrap();
                assert_eq!(section, Section::Data);
                assert_eq!(mesh.layout.start, Some(data + offset));
                // the 0x203 word holds the buffer's offset
                assert_eq!(u32_at(&b, commands + p.vertex_word as usize), offset);
                let values = p.box_at.unwrap();
                assert_eq!(
                    f32::from_bits(u32_at(&b, main + values as usize)),
                    mesh.bounds.unwrap().center[0]
                );
                assert_eq!(p.submeshes.len(), mesh.submeshes.len());
                for (s, sub) in p.submeshes.iter().zip(&mesh.submeshes) {
                    let list = s.list.unwrap();
                    assert_eq!(s.draws.len(), sub.draws.len());
                    for (d, draw) in s.draws.iter().zip(&sub.draws) {
                        assert_eq!(u32_at(&b, commands + d.address as usize), d.offset);
                        assert_eq!(d.width, if draw.wide { 2 } else { 1 });
                        let words =
                            command_words(&b, commands + list.0 as usize, list.1 as usize, 0x228)
                                .unwrap();
                        assert_eq!(u32_at(&b, words[0].at), draw.indices.len() as u32);
                    }
                }
            }
        }
    }

    #[test]
    fn a_file_without_models_or_tables_builds_no_reading_context() {
        let b = fixture(0x22);
        let bch = Bch::parse(&b).unwrap();
        let before = items::contexts_built();
        assert!(models(&bch).unwrap().is_empty());
        assert!(luts(&bch).unwrap().is_empty());
        assert_eq!(items::contexts_built(), before);
    }

    #[test]
    fn more_hostile_words_fail_that_model_only() {
        let b = testing::bch_model();
        let item = model_item(&b, 0);
        let main = header(&b).unwrap().main.offset as usize;
        let mesh0 = main + u32_at(&b, item + 64) as usize;
        let bones = main + u32_at(&b, item + 112) as usize;
        let lut_item = main + u32_at(&b, main + u32_at(&b, main + 4 * 12) as usize) as usize;
        // material count, submesh count, visibility-name count: 0xFFFFFFFF, without allocating
        for at in [item + 56, mesh0 + 20, item + 136] {
            let mut bad = b.clone();
            put_u32(&mut bad, at, u32::MAX);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| models(&bch).map(|m| m.into_iter().all(|m| m.is_err())));
            assert_eq!(r, Ok(true), "{at:#x}");
            assert!(peak < 64 << 10, "{peak} bytes allocated");
        }
        let mut bad = b.clone();
        put_u32(&mut bad, lut_item + 4, u32::MAX);
        let bch = Bch::parse(&bad).unwrap();
        let (r, peak) = peak_of(|| luts(&bch).is_err());
        assert!(r);
        assert!(peak < 64 << 10, "{peak} bytes allocated");
        // a bone its own parent, a bone whose parent comes after it
        for (at, parent) in [(bones + 100 + 4, 1u32), (bones + 4, 1)] {
            let mut bad = b.clone();
            put_u32(&mut bad, at, parent);
            let bch = Bch::parse(&bad).unwrap();
            assert!(models(&bch).unwrap()[0].is_err(), "{at:#x}");
        }
        // an index past the vertex buffer; a stride of 0
        let bch = Bch::parse(&b).unwrap();
        let indices = {
            let h = bch.header();
            let at = command_value(&b, 0x227);
            (h.data.offset + u32_at(&b, at)) as usize
        };
        let mut bad = b.clone();
        bad[indices..indices + 2].copy_from_slice(&200u16.to_le_bytes());
        assert!(models(&Bch::parse(&bad).unwrap()).unwrap()[0].is_err());
        let mut bad = b.clone();
        let config = command_value(&b, 0x205);
        let v = u32_at(&b, config);
        put_u32(&mut bad, config, v & !0x00FF_0000);
        assert!(models(&Bch::parse(&bad).unwrap()).unwrap()[0].is_err());
    }

    #[test]
    fn a_model_pointer_outside_the_main_section_fails_that_model_only() {
        let mut scene = testing::model_scene();
        let mut second = scene.models[0].clone();
        second.name = "other".into();
        second.materials[0].name = "skin2".into();
        scene.models.push(second);
        let b = testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene);
        assert!(
            models(&Bch::parse(&b).unwrap())
                .unwrap()
                .iter()
                .all(Result::is_ok)
        );
        // the second model's mesh array at the end of main: an end pointer, which the
        // relocation check lets pass
        let main = header(&b).unwrap().main;
        let mut bad = b.clone();
        put_u32(&mut bad, model_item(&b, 1) + 64, main.len);
        let bch = Bch::parse(&bad).unwrap();
        let list = models(&bch).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].is_ok());
        assert!(matches!(list[1], Err(H3dError::Format { .. })));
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
            broken(&ok),
            Some(H3dError::Relocation { flag: 4, .. })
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
            broken(&b),
            Some(H3dError::Relocation { flag: 4, .. })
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
        // every item of the texture slot names the first item's command list
        let main = header(&b).unwrap().main.offset as usize;
        let table = main + u32_at(&b, main + 3 * 12) as usize;
        let first = main + u32_at(&b, table) as usize;
        for i in 1..specs.len() {
            let item = main + u32_at(&b, table + i * 4) as usize;
            for k in [0, 4] {
                let v = u32_at(&b, first + k);
                put_u32(&mut b, item + k, v);
            }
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
            testing::bch_model(),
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
                        let _ = models(&bch);
                        let _ = luts(&bch);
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
        let b = testing::bch_model();
        for n in 0..b.len() {
            let r = Bch::parse(&b[..n]).and_then(|bch| {
                let _ = luts(&bch);
                models(&bch).map(|_| ())
            });
            assert!(r.is_err(), "model fixture, {n} bytes");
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

    /// The animations of slot `slot` that read.
    fn read_slot(bch: &Bch, slot: u8) -> Vec<H3dAnimation> {
        animations(bch, Slot::Raw(slot))
            .unwrap()
            .into_iter()
            .map(|(name, a)| a.unwrap_or_else(|e| panic!("{name}: {e}")))
            .collect()
    }

    fn curve_of(c: &Channel) -> &H3dCurve {
        match c {
            Channel::Curve(c) => c,
            other => panic!("not a curve: {other:?}"),
        }
    }

    #[test]
    fn animation_items_elements_and_curves_read_back() {
        let b = testing::bch_animated();
        let bch = Bch::parse(&b).unwrap();
        for slot in [8, 9] {
            assert_eq!(support(0x22, Slot::Raw(slot)), Support::Read);
            assert_eq!(support(0x07, Slot::Raw(slot)), Support::Read);
        }
        let wave = read_slot(&bch, 8);
        assert_eq!(wave.len(), 1);
        assert_eq!((wave[0].name.as_str(), wave[0].frames), ("wave", 20.0));
        let [arm, root] = &wave[0].elements[..] else {
            panic!("{:?}", wave[0].elements)
        };
        assert_eq!((arm.name.as_str(), arm.target, arm.kind), ("arm", 0, 4));
        let H3dValue::Transform(t) = &arm.value else {
            panic!("{:?}", arm.value)
        };
        assert!(t[..3].iter().all(|c| *c == Channel::Absent));
        assert_eq!(t[3], Channel::Constant(0.0));
        assert_eq!(t[7], Channel::Constant(2.0));
        let turn = curve_of(&t[5]);
        assert_eq!((turn.start, turn.end), (0.0, 20.0));
        // 0x22 holds one segment: the curve itself
        assert_eq!(turn.segments.len(), 1);
        let seg = &turn.segments[0];
        assert_eq!(
            (seg.start, seg.end, seg.interpolation, seg.format),
            (0.0, 20.0, 1, 0)
        );
        assert_eq!(seg.keys.len(), 2);
        assert_eq!(seg.keys[1].frame, 20.0);
        assert_eq!(seg.keys[1].value, std::f32::consts::FRAC_PI_2);
        let H3dValue::Baked(baked) = &root.value else {
            panic!("{:?}", root.value)
        };
        assert_eq!(baked.scale, None);
        assert_eq!(baked.translation, Some(Part::Constant(vec![0.0; 3])));
        let Some(Part::Track(track)) = &baked.rotation else {
            panic!("{:?}", baked.rotation)
        };
        assert_eq!((track.start, track.end, track.width), (0.0, 2.0, 4));
        assert_eq!(track.values.len(), 12);
        assert_eq!(&track.values[..4], &[0.0, 0.0, 0.0, 1.0]);

        let glow = read_slot(&bch, 9);
        assert_eq!(glow.len(), 1);
        assert_eq!((glow[0].name.as_str(), glow[0].frames), ("glow", 10.0));
        let targets: Vec<(u16, u16)> = glow[0]
            .elements
            .iter()
            .map(|e| (e.target, e.kind))
            .collect();
        assert_eq!(targets, [(1, 5), (19, 2), (20, 0), (18, 5), (13, 6)]);
        assert!(glow[0].elements.iter().all(|e| e.name == "skin"));
        let H3dValue::Channels(red) = &glow[0].elements[0].value else {
            panic!()
        };
        assert_eq!(red.len(), 4);
        assert_eq!(curve_of(&red[0]).keys().count(), 2);
        assert!(red[1..].iter().all(|c| *c == Channel::Absent));
        assert_eq!(
            glow[0].elements[1].value,
            H3dValue::Channels(vec![Channel::Constant(2.0), Channel::Constant(3.0)])
        );
        assert_eq!(glow[0].textures, ["other", "tex"]);
        assert!(wave[0].textures.is_empty());

        let blink = read_slot(&bch, 10);
        assert_eq!((blink[0].name.as_str(), blink[0].frames), ("blink", 4.0));
        let body = &blink[0].elements[0];
        assert_eq!((body.name.as_str(), body.target), ("body", 0x32));
        let want = H3dShown {
            start: 0.0,
            end: 4.0,
            raw: 0,
            frames: vec![true, true, false, false, true],
        };
        assert_eq!(body.value, H3dValue::Shown(want));
    }

    #[test]
    fn a_visibility_or_texture_list_past_the_file_fails_its_animation_alone() {
        let b = testing::bch_animated();
        let main = header(&b).unwrap().main.offset as usize;
        // the frame count of `blink`, the texture count of `glow`
        let blink = slot_item(&b, 10, 0);
        let element = main + u32_at(&b, main + u32_at(&b, blink + 12) as usize) as usize;
        for (slot, at) in [(10, element + 24), (9, slot_item(&b, 9, 0) + 28)] {
            for n in [1 << 20, u32::MAX] {
                let mut bad = b.clone();
                put_u32(&mut bad, at, n);
                let bch = Bch::parse(&bad).unwrap();
                let (r, peak) = peak_of(|| animations(&bch, Slot::Raw(slot)).unwrap());
                assert!(r[0].1.is_err(), "slot {slot}, count {n}");
                assert!(peak < 64 << 10, "slot {slot}: {peak} bytes allocated");
                assert!(animations(&bch, Slot::Raw(8)).unwrap()[0].1.is_ok());
            }
        }
    }

    #[test]
    fn texture_coordinates_read_with_the_matrices_in_the_list() {
        let moved = testing::CoordSpec {
            mapping: 3,
            scale: [2.0, 3.0],
            rotation: 0.5,
            translation: [0.25, -0.5],
            source: 5.0,
            ..testing::CoordSpec::default()
        };
        let mut scene = testing::model_scene();
        scene.models[0].materials[0].coords =
            [testing::CoordSpec::plain(2.0), moved, Default::default()];
        scene.models[0].materials[0].uniforms = true;
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21, 0x22] {
            let b = testing::scene(compat, 15, &[], &scene);
            let bch = Bch::parse(&b).unwrap();
            let m = models(&bch).unwrap().remove(0).unwrap();
            let p = m.materials[0].params.clone().unwrap();
            let want = H3dCoord {
                style: 0,
                mapping: 3,
                scale: [2.0, 3.0],
                rotation: 0.5,
                translation: [0.25, -0.5],
            };
            assert_eq!(p.coords[1], want, "{compat:#x}");
            assert_eq!(p.coords[2], H3dCoord::default());
            assert_eq!(p.uniform(10), Some([2.0, 5.0, 0.0, 0.0]));
            let [u, v] = moved.rows();
            assert_eq!(p.uniform(14), Some([u[0], u[1], 0.0, u[2]]));
            assert_eq!(p.uniform(15), Some([v[0], v[1], 0.0, v[2]]));
            assert_eq!(p.uniform(13), Some([0.0, 0.0, 1.0, 0.0]));
            assert_eq!(p.uniform(19), Some([0.0, 0.0, 0.25, -0.5]));
            assert_eq!(p.uniform(20), None);
            // the same words by their places in the file
            let list = bch.span(Section::Commands).offset as usize + p.list.0 as usize;
            for index in 10..=19 {
                let at = uniform_words(&b, list, p.list.1 as usize, index).unwrap();
                assert_eq!(at.len(), 1, "{compat:#x} number {index}");
                let words = at[0].map(|at| f32::from_bits(u32_at(&b, at)));
                let [x, y, z, w] = p.uniform(index).unwrap();
                assert_eq!(words, [w, z, y, x]);
            }
            let none = uniform_words(&b, list, p.list.1 as usize, 20).unwrap();
            assert!(none.is_empty());
        }
    }

    /// A 0x22 file with one skeletal animation whose only element holds `curve` as its
    /// rotation z.
    fn one_curve(compat: u8, curve: testing::CurveSpec) -> Vec<u8> {
        use testing::{AnimSpec, ElementSpec, WordSpec};
        let mut words = vec![WordSpec::Zero; 9];
        words[5] = WordSpec::Curve(curve);
        let scene = testing::Scene {
            animations: vec![AnimSpec {
                slot: 8,
                name: "a".into(),
                frames: 30.0,
                repeat: 0,
                textures: Vec::new(),
                elements: vec![ElementSpec {
                    name: "bone".into(),
                    target: 0,
                    kind: 4,
                    flags: 0x70000 | 0x1C00000 | 3 << 9,
                    words,
                }],
            }],
            ..testing::Scene::default()
        };
        testing::scene(compat, 15, &[], &scene)
    }

    /// The keys `curve` reads as in 0x22; the older versions, which store it behind a wrapper
    /// as one segment, read the same.
    fn keys_of(curve: testing::CurveSpec) -> Vec<H3dKey> {
        let read = |compat| {
            let b = one_curve(compat, curve.clone());
            let bch = Bch::parse(&b).unwrap();
            let a = read_slot(&bch, 8);
            let H3dValue::Transform(t) = &a[0].elements[0].value else {
                panic!()
            };
            curve_of(&t[5]).keys().copied().collect::<Vec<_>>()
        };
        let keys = read(0x22);
        for compat in [0x04, 0x07, 0x08, 0x20] {
            assert_eq!(read(compat), keys, "{compat:#x}");
        }
        keys
    }

    #[test]
    fn every_bch_key_format_decodes_as_the_survey_says() {
        let key = |frame, value, in_slope, out_slope| H3dKey {
            frame,
            value,
            in_slope,
            out_slope,
        };
        let quantised = |format: u8, keys: Vec<[u32; 4]>| testing::CurveSpec {
            start: 1.0,
            end: 30.0,
            repeat: [0, 0],
            index: 0,
            interpolation: 2,
            format,
            scale: 0.5,
            offset: 1.0,
            frame_scale: 2.0,
            keys,
            segments: Vec::new(),
        };
        let f = f32::to_bits;
        // format 0: f32 frame, value, in, out; the start is added to the frame
        let mut c = quantised(0, vec![[f(2.0), f(3.0), f(0.5), f(-0.25)]]);
        c.frame_scale = 9.0;
        assert_eq!(keys_of(c), [key(3.0, 3.0, 0.5, -0.25)]);
        // format 1: 12-bit frame, 20-bit value; s16 slopes / 256
        let c = quantised(
            1,
            vec![[4, 100, 256, (-512i16) as u16 as u32], [5, 0xFFFFF, 0, 0]],
        );
        assert_eq!(
            keys_of(c),
            [
                key(9.0, 51.0, 1.0, -2.0),
                key(11.0, 0xFFFFF as f32 * 0.5 + 1.0, 0.0, 0.0)
            ]
        );
        // format 2: u8 frame, u16 value, 12-bit signed slopes / 32
        let c = quantised(2, vec![[3, 7, 0xFE0, 64]]);
        assert_eq!(keys_of(c), [key(7.0, 4.5, -1.0, 2.0)]);
        // format 3: f32 frame, value, one slope
        let c = quantised(3, vec![[f(2.0), f(5.0), f(0.5), 0]]);
        assert_eq!(keys_of(c), [key(3.0, 5.0, 0.5, 0.5)]);
        // format 4: u16 frame / 32, u16 value, s16 slope / 256
        let c = quantised(4, vec![[64, 9, 128, 0]]);
        assert_eq!(keys_of(c), [key(5.0, 5.5, 0.5, 0.5)]);
        // format 5: 8-bit frame, 12-bit value, 12-bit signed slope / 32
        let c = quantised(5, vec![[6, 0x123, 0xFC0, 0]]);
        assert_eq!(
            keys_of(c),
            [key(13.0, 0x123 as f32 * 0.5 + 1.0, -2.0, -2.0)]
        );
        // format 6: f32 frame and value, no slope
        let c = quantised(6, vec![[f(4.0), f(-1.0), 0, 0]]);
        assert_eq!(keys_of(c), [key(5.0, -1.0, 0.0, 0.0)]);
        // format 7: 12-bit frame and 20-bit value, no slope
        let c = quantised(7, vec![[0xFFF, 2, 0, 0]]);
        assert_eq!(keys_of(c), [key(0xFFF as f32 * 2.0 + 1.0, 2.0, 0.0, 0.0)]);
    }

    #[test]
    fn a_material_animation_of_90000_frames_reads_and_a_skeletal_one_is_capped() {
        let mut b = testing::bch_animated();
        let item = slot_item(&b, 9, 0);
        put_u32(&mut b, item + 8, 90000f32.to_bits());
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(read_slot(&bch, 9)[0].frames, 90000.0);
        // skeletal animations are stepped frame by frame on export: 65,536 at most
        let mut b = testing::bch_animated();
        let item = slot_item(&b, 8, 0);
        put_u32(&mut b, item + 8, 65536f32.to_bits());
        assert_eq!(read_slot(&Bch::parse(&b).unwrap(), 8)[0].frames, 65536.0);
        put_u32(&mut b, item + 8, 65537f32.to_bits());
        let bch = Bch::parse(&b).unwrap();
        assert!(animations(&bch, Slot::Raw(8)).unwrap()[0].1.is_err());
    }

    #[test]
    fn non_finite_scales_and_constants_are_not_numbers_to_play() {
        let b = testing::bch_animated();
        let main = header(&b).unwrap().main.offset as usize;
        let item = slot_item(&b, 8, 0);
        let table = main + u32_at(&b, item + 12) as usize;
        let arm = main + u32_at(&b, table) as usize;
        let curve = main + u32_at(&b, arm + 12 + 5 * 4) as usize;
        // a curve whose value scale, offset or frame scale is no number is refused
        for at in [curve + 16, curve + 20, curve + 24] {
            for v in [f32::NAN, f32::INFINITY] {
                let mut bad = b.clone();
                put_u32(&mut bad, at, v.to_bits());
                let bch = Bch::parse(&bad).unwrap();
                assert!(
                    animations(&bch, Slot::Raw(8)).unwrap()[0].1.is_err(),
                    "{at:#x} {v}"
                );
            }
        }
        // a constant that is no number is not played
        let mut bad = b.clone();
        put_u32(&mut bad, arm + 12 + 7 * 4, f32::NAN.to_bits());
        let bch = Bch::parse(&bad).unwrap();
        let a = read_slot(&bch, 8);
        let H3dValue::Transform(t) = &a[0].elements[0].value else {
            panic!()
        };
        assert!(matches!(t[7], Channel::Unmatched(_)), "{:?}", t[7]);
    }

    #[test]
    fn repeated_element_offsets_are_refused_without_allocating() {
        use testing::{AnimSpec, ElementSpec, Scene, WordSpec};
        // 2^21 table entries, all naming the first of them: a 9-word element each
        let n = 1usize << 21;
        let element = ElementSpec {
            name: "bone".into(),
            target: 0,
            kind: 4,
            flags: 0xEFC0,
            words: vec![WordSpec::Value(1.0); 9],
        };
        let scene = Scene {
            animations: vec![AnimSpec {
                slot: 8,
                name: "a".into(),
                frames: 1.0,
                repeat: n - 1,
                textures: Vec::new(),
                elements: vec![element],
            }],
            ..Scene::default()
        };
        let bad = testing::scene(0x22, 15, &[], &scene);
        let bch = Bch::parse(&bad).unwrap();
        let (r, peak) = peak_of(|| {
            animations(&bch, Slot::Raw(8)).map(|l| l.into_iter().all(|(_, a)| a.is_err()))
        });
        assert_ne!(r, Ok(false));
        // the relocation map of the file is the only thing that grows with it
        let (_, map) = peak_of(|| items::Ctx::new(&bch));
        assert!(
            peak < map + (1 << 20),
            "{peak} bytes allocated, {map} for the map"
        );
    }

    #[test]
    fn aliased_textures_are_refused_within_a_decoded_budget() {
        for shared_item in [true, false] {
            let b = testing::aliased_textures(512, shared_item);
            let bch = Bch::parse(&b).unwrap();
            let (r, peak) = peak_of(|| super::textures(&bch));
            let ok: Vec<BchTexture> = r.unwrap().into_iter().filter_map(|(_, t)| t.ok()).collect();
            let decoded: u64 = ok.iter().map(texture::decoded_size).sum();
            assert!(
                decoded <= texture::DECODED_PER_BYTE * u64::from(bch.header().extent()),
                "{shared_item}: {} textures decode to {decoded} bytes",
                ok.len()
            );
            assert!(peak < 1 << 20, "{shared_item}: {peak} bytes allocated");
        }
    }

    #[test]
    fn repeated_type_5_elements_are_refused_without_allocating() {
        use testing::{AnimSpec, ElementSpec, Scene, WordSpec};
        // 2^20 table entries naming one 4-word element: 5 budget words each, under 2^24
        let n = 1usize << 20;
        let element = ElementSpec {
            name: "mat".into(),
            target: 0,
            kind: 5,
            flags: 0xF,
            words: vec![WordSpec::Value(1.0); 4],
        };
        let scene = Scene {
            animations: vec![AnimSpec {
                slot: 9,
                name: "a".into(),
                frames: 1.0,
                repeat: n - 1,
                textures: Vec::new(),
                elements: vec![element],
            }],
            ..Scene::default()
        };
        let bad = testing::scene(0x22, 15, &[], &scene);
        let bch = Bch::parse(&bad).unwrap();
        let (_, map) = peak_of(|| items::Ctx::new(&bch));
        let (r, peak) = peak_of(|| {
            animations(&bch, Slot::Raw(9)).map(|l| l.into_iter().all(|(_, a)| a.is_err()))
        });
        assert_eq!(r, Ok(true));
        assert!(
            peak < map + (1 << 20),
            "{peak} bytes allocated, {map} for the map"
        );
    }

    #[test]
    fn a_relocated_word_marked_constant_is_unmatched() {
        // rotation z's word points to a curve, but its flags call it a constant
        let mut c = testing::CurveSpec::floats(0.0, 1.0, 1, &[[0.0, 1.0, 0.0, 0.0]]);
        c.index = 0;
        let mut b = one_curve(0x22, c);
        let item = slot_item(&b, 8, 0);
        let main = header(&b).unwrap().main.offset as usize;
        let element = main + u32_at(&b, main + u32_at(&b, item + 12) as usize) as usize;
        let flags = u32_at(&b, element + 8);
        put_u32(&mut b, element + 8, flags | 1 << 11);
        let bch = Bch::parse(&b).unwrap();
        let a = read_slot(&bch, 8);
        let H3dValue::Transform(t) = &a[0].elements[0].value else {
            panic!()
        };
        assert!(matches!(t[5], Channel::Unmatched(_)), "{:?}", t[5]);
    }

    #[test]
    fn animation_slots_11_to_13_are_not_read() {
        let b = testing::bch_animated();
        let bch = Bch::parse(&b).unwrap();
        for slot in [11, 12, 13] {
            assert_eq!(support(0x22, Slot::Raw(slot)), Support::NotReadYet);
            assert!(
                matches!(
                    animations(&bch, Slot::Raw(slot)),
                    Err(H3dError::NotReadYet { .. })
                ),
                "slot {slot}"
            );
            // their names are in the content header
            assert_eq!(bch.entries(Slot::Raw(slot)).unwrap().len(), 1);
        }
    }

    #[test]
    fn hostile_animation_counts_fail_without_allocating() {
        let b = testing::bch_animated();
        let main = header(&b).unwrap().main.offset as usize;
        let item = slot_item(&b, 8, 0);
        let table = main + u32_at(&b, item + 12) as usize;
        let arm = main + u32_at(&b, table) as usize;
        let root = main + u32_at(&b, table + 4) as usize;
        let curve = main + u32_at(&b, arm + 12 + 5 * 4) as usize;
        let track = main + u32_at(&b, root + 12 + 4) as usize;
        let fails = |bad: &[u8], what: &str| {
            let bch = Bch::parse(bad).unwrap();
            let (r, peak) = peak_of(|| {
                animations(&bch, Slot::Raw(8)).map(|l| l.into_iter().all(|(_, a)| a.is_err()))
            });
            assert_ne!(r, Ok(false), "{what}");
            assert!(peak < 64 << 10, "{what}: {peak} bytes allocated");
        };
        // an element count of 0xFFFFFFFF
        let mut bad = b.clone();
        put_u32(&mut bad, item + 16, u32::MAX);
        fails(&bad, "element count");
        // a key count of 0xFFFF (the field is a u16) whose keys run past main
        let mut bad = b.clone();
        bad[curve + 14..curve + 16].copy_from_slice(&u16::MAX.to_le_bytes());
        fails(&bad, "key count");
        // frame counts that are not numbers, negative or past any animation
        for frames in [f32::NAN, -1.0, f32::INFINITY, 1e30, 2e6] {
            let mut bad = b.clone();
            put_u32(&mut bad, item + 8, frames.to_bits());
            fails(&bad, &format!("frames {frames}"));
        }
        // a track that ends far away, or before it starts
        for end in [1e30, f32::NAN, -5.0, 70000.0] {
            let mut bad = b.clone();
            put_u32(&mut bad, track + 4, end.to_bits());
            fails(&bad, &format!("track end {end}"));
        }
        // a value type no layout is known for
        let mut bad = b.clone();
        bad[arm + 6..arm + 8].copy_from_slice(&9u16.to_le_bytes());
        fails(&bad, "type 9");
        // a key format past 7 and an interpolation past 2
        for (at, v) in [(curve + 13, 8u8), (curve + 12, 3)] {
            let mut bad = b.clone();
            bad[at] = v;
            fails(&bad, &format!("byte {v}"));
        }
    }

    /// Survey B's read gate (table 9), copied: the slots each compat value reads. Models carry
    /// their skeleton; "–" and `raw` are not read.
    const GATE: [(u8, &[u8]); 6] = [
        (0x22, &[0, 1, 2, 3, 4, 5, 7, 8, 9, 10]),
        (0x21, &[0, 1, 2, 3, 4, 5, 8, 9, 10]),
        (0x07, &[0, 1, 2, 3, 4, 8, 9, 10]),
        (0x08, &[0, 1, 2, 3, 4, 5, 7, 8, 9, 10]),
        (0x20, &[0, 1, 2, 3, 8, 9, 10]),
        (0x04, &[0, 1, 2, 3, 4, 8, 9, 10]),
    ];

    fn slot_of(k: u8) -> Slot {
        match k {
            0 => Slot::Models,
            1 => Slot::Materials,
            2 => Slot::Shaders,
            3 => Slot::Textures,
            4 => Slot::Luts,
            n => Slot::Raw(n),
        }
    }

    #[test]
    fn support_matches_the_survey_gate_table() {
        for (compat, read) in GATE {
            for k in 0..15u8 {
                let want = if read.contains(&k) {
                    Support::Read
                } else {
                    Support::NotReadYet
                };
                assert_eq!(support(compat, slot_of(k)), want, "{compat:#x} slot {k}");
            }
        }
    }

    #[test]
    fn an_ungated_version_shows_not_read_yet() {
        // 0x07 reads its shaders and textures; its lights and fog are not read yet
        let b = testing::scene(0x07, 15, &[("tex", 8, 8, 0, 1)], &testing::lit_scene());
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(textures(&bch).unwrap().len(), 1);
        assert_eq!(shaders(&bch).unwrap().len(), 1);
        assert_eq!(
            lights(&bch).unwrap_err(),
            H3dError::NotReadYet {
                compat: 0x07,
                slot: Slot::Raw(5)
            }
        );
        assert!(matches!(fogs(&bch), Err(H3dError::NotReadYet { .. })));
        // 0x21 reads no fog (it has no items in the samples)
        let b = testing::scene(0x21, 15, &[("tex", 8, 8, 0, 1)], &testing::lit_scene());
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(textures(&bch).unwrap().len(), 1);
        assert!(matches!(fogs(&bch), Err(H3dError::NotReadYet { .. })));
    }

    #[test]
    fn a_0x21_bch_reads_as_its_0x22_twin() {
        // the fixture lays 0x21 out as 0x22 (survey table 9: every rule passes)
        for scene in [testing::model_scene(), testing::animated_scene()] {
            let b22 = testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene);
            let mut b21 = b22.clone();
            b21[4] = 0x21;
            b21[5] = 0x21;
            let (bch21, bch22) = (Bch::parse(&b21).unwrap(), Bch::parse(&b22).unwrap());
            // the same, but for the visibility bits: read in 0x22 alone (survey §12.1)
            let unbitted = |bch: &Bch| -> Vec<H3dModel> {
                models(bch)
                    .unwrap()
                    .into_iter()
                    .map(|m| H3dModel {
                        bits: Vec::new(),
                        bit_set: None,
                        ..m.unwrap()
                    })
                    .collect()
            };
            assert_eq!(unbitted(&bch21), unbitted(&bch22));
            assert_eq!(luts(&bch21).unwrap(), luts(&bch22).unwrap());
            for slot in [8, 9] {
                assert_eq!(
                    animations(&bch21, Slot::Raw(slot)).unwrap(),
                    animations(&bch22, Slot::Raw(slot)).unwrap()
                );
            }
        }
    }

    #[test]
    fn a_baked_part_that_is_no_number_fails_its_animation() {
        // a constant translation and a rotation track, each with a value that is no number
        for at in ["constant", "track"] {
            let mut scene = testing::animated_scene();
            let root = &mut scene.animations[0].elements[1];
            match (at, &mut root.words[..]) {
                ("constant", [.., testing::WordSpec::Floats(v)]) => v[1] = f32::NAN,
                ("track", [_, testing::WordSpec::Track { values, .. }, _]) => {
                    values[5] = f32::INFINITY
                }
                _ => unreachable!(),
            }
            let b = testing::scene(0x22, 15, &[], &scene);
            let bch = Bch::parse(&b).unwrap();
            let list = animations(&bch, Slot::Raw(8)).unwrap();
            let e = list[0].1.as_ref().unwrap_err().to_string();
            assert!(e.contains("not a number"), "{at}: {e}");
        }
    }

    /// The models of `scene` in `compat` read as they do in 0x22: the same names, materials (with
    /// their parameters where `compat` reads them, none where not), skeleton, meshes, draws and
    /// vertex values. The vertex buffers' places differ with the header's length.
    fn reads_as_0x22(compat: u8, scene: &testing::Scene) {
        let b22 = testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], scene);
        let bx = testing::scene(compat, 15, &[("tex", 8, 8, 0, 1)], scene);
        let (bch22, bchx) = (Bch::parse(&b22).unwrap(), Bch::parse(&bx).unwrap());
        let (m22, mx) = (models(&bch22).unwrap(), models(&bchx).unwrap());
        assert_eq!(m22.len(), mx.len());
        let params = support(compat, Slot::Materials) == Support::Read;
        for (a, b) in m22.into_iter().zip(mx) {
            let (a, b) = (a.unwrap(), b.unwrap_or_else(|e| panic!("{compat:#x}: {e}")));
            assert_eq!(
                (&a.name, &a.bones, &a.visibility),
                (&b.name, &b.bones, &b.visibility)
            );
            assert_eq!(a.materials.len(), b.materials.len());
            for (ma, mb) in a.materials.iter().zip(&b.materials) {
                assert_eq!(
                    (&ma.name, &ma.textures, &ma.units, ma.borders),
                    (&mb.name, &mb.textures, &mb.units, mb.borders),
                    "{compat:#x}"
                );
                assert_eq!(mb.borders, [0xFF00_0001, 0xFF00_0011, 0xFF00_0021]);
                if params {
                    // the same values; where they lie differs by layout
                    // 0x04 does not read the five colours, and its raw words lie elsewhere
                    let old = compat == 0x04;
                    let placeless = |p: &Option<H3dParams>| {
                        p.clone().map(|p| H3dParams {
                            at: 0,
                            list: (0, 0),
                            colors: if old { None } else { p.colors },
                            raw: if old { Vec::new() } else { p.raw },
                            ..p
                        })
                    };
                    if old {
                        assert_eq!(mb.params.as_ref().unwrap().colors, None);
                    }
                    assert_eq!(placeless(&ma.params), placeless(&mb.params), "{compat:#x}");
                } else {
                    assert!(ma.params.is_some() && mb.params.is_none(), "{compat:#x}");
                }
            }
            assert_eq!(a.meshes.len(), b.meshes.len());
            for (x, y) in a.meshes.iter().zip(&b.meshes) {
                assert_eq!(
                    (x.material, x.visibility, x.layer, x.center, x.vertices),
                    (y.material, y.visibility, y.layer, y.center, y.vertices)
                );
                assert_eq!(
                    (&x.submeshes, x.bounds),
                    (&y.submeshes, y.bounds),
                    "{compat:#x}"
                );
                let (lx, ly) = (&x.layout, &y.layout);
                assert_eq!(
                    (&lx.attributes, lx.stride, lx.uniforms),
                    (&ly.attributes, ly.stride, ly.uniforms)
                );
                for attr in &lx.attributes {
                    for v in 0..x.vertices {
                        assert_eq!(lx.get(&b22, attr, v), ly.get(&bx, attr, v), "{compat:#x}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_0x07_bch_reads_its_models_with_88_byte_model_materials() {
        reads_as_0x22(0x07, &testing::model_scene());
        reads_as_0x22(0x07, &testing::skinned_triangle_scene());
    }

    #[test]
    fn a_0x08_bch_reads_its_models_lights_and_fog() {
        reads_as_0x22(0x08, &testing::model_scene());
        reads_as_0x22(0x08, &testing::skinned_triangle_scene());
        let b22 = testing::scene(0x22, 15, &[], &testing::lit_scene());
        let b08 = testing::scene(0x08, 15, &[], &testing::lit_scene());
        let (b22, b08) = (Bch::parse(&b22).unwrap(), Bch::parse(&b08).unwrap());
        assert_eq!(lights(&b08).unwrap(), lights(&b22).unwrap());
        assert_eq!(fogs(&b08).unwrap(), fogs(&b22).unwrap());
        assert_eq!(shaders(&b08).unwrap().len(), 1);
    }

    #[test]
    fn a_0x08_box_is_stored_transposed() {
        // a box turned about z: 0x22 stores the axes as columns, 0x08 the transpose
        let (c, s) = (0.6f32, 0.8f32);
        let axes = [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0];
        let transposed = [c, s, 0.0, -s, c, 0.0, 0.0, 0.0, 1.0];
        let read = |compat: u8, stored: [f32; 9]| {
            let mut b = testing::scene(compat, 15, &[], &testing::model_scene());
            let m = models(&Bch::parse(&b).unwrap()).unwrap().remove(0).unwrap();
            let main = header(&b).unwrap().main.offset as usize;
            let values = main + m.meshes[0].places.box_at.unwrap() as usize;
            for (i, v) in stored.iter().enumerate() {
                put_u32(&mut b, values + 12 + 4 * i, v.to_bits());
            }
            let m = models(&Bch::parse(&b).unwrap()).unwrap().remove(0).unwrap();
            m.meshes[0].bounds.unwrap()
        };
        let modern = read(0x22, axes);
        assert_eq!(modern.axes, axes);
        assert_eq!(read(0x08, transposed), modern);
        // the other versions store it as 0x22 does
        assert_eq!(read(0x21, axes), modern);
        assert_eq!(read(0x07, axes), modern);
        let p = [modern.center[0] + 0.1, modern.center[1], modern.center[2]];
        assert_eq!(read(0x08, transposed).excess(p), modern.excess(p));
    }

    #[test]
    fn a_0x20_bch_reads_its_models() {
        reads_as_0x22(0x20, &testing::model_scene());
        // 0x20 has no lookup tables in the samples: not read
        let b = testing::scene(0x20, 15, &[], &testing::model_scene());
        assert!(matches!(
            luts(&Bch::parse(&b).unwrap()),
            Err(H3dError::NotReadYet { .. })
        ));
    }

    #[test]
    fn a_0x04_bch_reads_its_models_and_264_byte_material_parameters() {
        // stages, constants, blend colour, selector, LUT names and name as 0x22's
        reads_as_0x22(0x04, &testing::model_scene());
        let b = testing::scene(0x04, 15, &[], &testing::model_scene());
        let bch = Bch::parse(&b).unwrap();
        assert_eq!(luts(&bch).unwrap().len(), 1);
        assert_eq!(support(0x04, Slot::Materials), Support::Read);
        // the five colours (+84, bounds-only) stay raw words, as stored
        let m = models(&bch).unwrap().remove(0).unwrap();
        let p = m.materials[0].params.as_ref().unwrap();
        let stored: Vec<u32> = (0..5)
            .map(|i| p.raw.iter().find(|r| r.0 == 84 + 4 * i).unwrap().1)
            .collect();
        assert_eq!(stored, testing::model_scene().models[0].materials[0].colors);
        // the 14-entry content header of one family reads the same
        let b14 = testing::scene(0x04, 14, &[], &testing::model_scene());
        let m = models(&Bch::parse(&b14).unwrap()).unwrap();
        assert_eq!(m[0].as_ref().unwrap().bones.len(), 2);
    }

    #[test]
    fn index_widths_follow_each_compat_values_flags() {
        // model_scene has a 16-bit and an 8-bit index list
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21, 0x22] {
            let b = testing::scene(compat, 15, &[], &testing::model_scene());
            let m = models(&Bch::parse(&b).unwrap()).unwrap().remove(0).unwrap();
            let wide: Vec<bool> = m
                .meshes
                .iter()
                .flat_map(|x| &x.submeshes)
                .flat_map(|s| &s.draws)
                .map(|d| d.wide)
                .collect();
            assert_eq!(wide, [true, false], "{compat:#x}");
        }
    }

    #[test]
    fn older_versions_read_their_animations_as_0x22s() {
        let modern = testing::scene(0x22, 15, &[], &testing::animated_scene());
        let modern = Bch::parse(&modern).unwrap();
        for compat in [0x04, 0x07, 0x08, 0x20] {
            let b = testing::scene(compat, 15, &[], &testing::animated_scene());
            let bch = Bch::parse(&b).unwrap();
            // the curves behind their wrappers read as 0x22's, element by element
            for slot in [8, 9, 10] {
                assert_eq!(support(compat, Slot::Raw(slot)), Support::Read);
                assert_eq!(
                    read_slot(&bch, slot),
                    read_slot(&modern, slot),
                    "{compat:#x}"
                );
            }
            assert!(matches!(
                animations(&bch, Slot::Raw(11)),
                Err(H3dError::NotReadYet { .. })
            ));
        }
    }

    #[test]
    fn an_element_without_a_name_reads_with_an_empty_one() {
        let mut scene = testing::animated_scene();
        scene.animations[1].elements[0].name = String::new();
        let b = testing::scene(0x07, 15, &[], &scene);
        let glow = read_slot(&Bch::parse(&b).unwrap(), 9);
        assert_eq!(glow[0].elements[0].name, "");
        assert_eq!(glow[0].elements[1].name, "skin");
    }

    /// An older version's file whose skeletal animation holds `curve` as rotation z.
    fn old_curve(compat: u8, curve: testing::CurveSpec) -> Result<H3dCurve, H3dError> {
        let b = one_curve(compat, curve);
        let bch = Bch::parse(&b).unwrap();
        let a = animations(&bch, Slot::Raw(8)).unwrap().remove(0).1?;
        let H3dValue::Transform(t) = &a.elements[0].value else {
            panic!()
        };
        Ok(curve_of(&t[5]).clone())
    }

    #[test]
    fn older_curves_read_each_segment_from_its_own_start() {
        let f = f32::to_bits;
        // three segments: floats over 0–10, a constant over 10–15, 7-bit keys over 15–25
        let mut c = testing::CurveSpec::floats(
            0.0,
            10.0,
            1,
            &[[0.0, 1.0, 0.0, 0.0], [10.0, 2.0, 0.0, 0.0]],
        );
        c.repeat = [1, 2];
        c.index = 3;
        let constant = testing::CurveSpec {
            format: 8,
            keys: vec![[0, f(5.0), 0, 0]],
            ..testing::CurveSpec::floats(10.0, 15.0, 0, &[])
        };
        let quantised = testing::CurveSpec {
            format: 7,
            scale: 0.5,
            offset: 1.0,
            frame_scale: 2.0,
            keys: vec![[0, 2, 0, 0], [5, 4, 0, 0]],
            ..testing::CurveSpec::floats(15.0, 25.0, 0, &[])
        };
        c.segments = vec![constant, quantised];
        for compat in [0x04, 0x07, 0x08, 0x20] {
            let curve = old_curve(compat, c.clone()).unwrap();
            assert_eq!((curve.start, curve.end), (0.0, 25.0), "{compat:#x}");
            assert_eq!((curve.before, curve.after, curve.index), (1, 2, 3));
            let spans: Vec<(f32, f32, u8)> = curve
                .segments
                .iter()
                .map(|s| (s.start, s.end, s.format))
                .collect();
            assert_eq!(spans, [(0.0, 10.0, 0), (10.0, 15.0, 8), (15.0, 25.0, 7)]);
            let keys: Vec<(f32, f32)> = curve.keys().map(|k| (k.frame, k.value)).collect();
            // the frames of the third count from 15, its values × 0.5 + 1
            assert_eq!(
                keys,
                [
                    (0.0, 1.0),
                    (10.0, 2.0),
                    (10.0, 5.0),
                    (15.0, 2.0),
                    (25.0, 3.0)
                ]
            );
        }
        // a format past 8, an interpolation past 2, segments out of order and a constant that
        // is no number are refused
        let mut bad = c.clone();
        bad.segments[1].format = 9;
        assert!(old_curve(0x08, bad).is_err());
        let mut bad = c.clone();
        bad.segments[0].interpolation = 3;
        assert!(old_curve(0x08, bad).is_err());
        let mut bad = c.clone();
        bad.segments[1].start = -1.0;
        assert!(old_curve(0x08, bad).is_err());
        let mut bad = c.clone();
        bad.segments[0].keys[0][1] = f(f32::NAN);
        assert!(old_curve(0x08, bad).is_err());
    }

    #[test]
    fn a_hostile_segment_count_fails_without_allocating() {
        let c = testing::CurveSpec::floats(0.0, 1.0, 1, &[[0.0, 1.0, 0.0, 0.0]]);
        let b = one_curve(0x08, c);
        let main = header(&b).unwrap().main.offset as usize;
        let item = slot_item(&b, 8, 0);
        let element = main + u32_at(&b, main + u32_at(&b, item + 12) as usize) as usize;
        let wrapper = main + u32_at(&b, element + 12 + 5 * 4) as usize;
        for count in [0, 1 << 20, u32::MAX] {
            let mut bad = b.clone();
            put_u32(&mut bad, wrapper + 16, count);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| animations(&bch, Slot::Raw(8)).map(|l| l[0].1.is_err()));
            assert_eq!(r, Ok(true), "{count}");
            assert!(peak < 1 << 20, "{count}: {peak} bytes");
        }
    }

    #[test]
    fn hostile_words_of_the_older_versions_fail_without_allocating() {
        // a 0x04 model's bone count (+108) and a 0x07 model's material count (+56)
        for (compat, at) in [(0x04, 108), (0x07, 56), (0x08, 68)] {
            let b = testing::scene(compat, 15, &[], &testing::model_scene());
            let mut bad = b.clone();
            put_u32(&mut bad, model_item(&b, 0) + at, u32::MAX);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| models(&bch).map(|m| m.into_iter().all(|m| m.is_err())));
            assert_eq!(r, Ok(true), "{compat:#x} +{at}");
            assert!(peak < 64 << 10, "{compat:#x}: {peak} bytes allocated");
        }
        // a visibility animation's element count
        for compat in [0x07, 0x08] {
            let b = testing::scene(compat, 15, &[], &testing::animated_scene());
            let item = slot_item(&b, 10, 0);
            let mut bad = b.clone();
            put_u32(&mut bad, item + 16, u32::MAX);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| {
                animations(&bch, Slot::Raw(10)).map(|l| l.into_iter().all(|(_, a)| a.is_err()))
            });
            assert_eq!(r, Ok(true), "{compat:#x}");
            assert!(peak < 64 << 10, "{compat:#x}: {peak} bytes allocated");
            // an element table that names one element over and over
            let table = header(&b).unwrap().main.offset as usize + u32_at(&b, item + 12) as usize;
            let first = u32_at(&b, table);
            let mut bad = b.clone();
            put_u32(&mut bad, item + 16, 1 << 20);
            let bch = Bch::parse(&bad).unwrap();
            let (r, peak) = peak_of(|| {
                animations(&bch, Slot::Raw(10)).map(|l| l.into_iter().all(|(_, a)| a.is_err()))
            });
            assert_eq!(r, Ok(true), "{compat:#x} {first:#x}");
            assert!(peak < 64 << 10, "{compat:#x}: {peak} bytes allocated");
        }
    }

    #[test]
    fn a_visibility_bit_of_0xffff_is_kept_raw() {
        // 60 0x07 model occurrences in the samples give a mesh this word (survey table 9 says
        // the rule passes; the real check found these): it is kept as stored, not indexed
        let mut scene = testing::model_scene();
        scene.models[0].meshes[0].group = 0xFFFF;
        let b = testing::scene(0x07, 15, &[], &scene);
        let m = models(&Bch::parse(&b).unwrap()).unwrap().remove(0).unwrap();
        assert_eq!(m.meshes[0].visibility, 0xFFFF);
        // any other bit past the set still fails the model
        scene.models[0].meshes[0].group = 2;
        let b = testing::scene(0x07, 15, &[], &scene);
        assert!(models(&Bch::parse(&b).unwrap()).unwrap()[0].is_err());
        // only 0x07 was seen with it: elsewhere the bit set's rule holds for every mesh
        scene.models[0].meshes[0].group = 0xFFFF;
        for compat in [0x04, 0x08, 0x20, 0x21, 0x22] {
            let b = testing::scene(compat, 15, &[], &scene);
            let m = models(&Bch::parse(&b).unwrap()).unwrap().remove(0);
            assert!(m.is_err(), "{compat:#x}");
        }
    }

    #[test]
    fn slot_10_of_a_14_slot_file_is_not_read() {
        // which slot a 14-slot header leaves out is not known: 8 and 9 are, 10 is not
        let b = testing::scene(0x04, 14, &[], &testing::animated_scene());
        let bch = Bch::parse(&b).unwrap();
        for slot in [8, 9] {
            assert_eq!(read_slot(&bch, slot).len(), 1);
        }
        assert!(matches!(
            animations(&bch, Slot::Raw(10)),
            Err(H3dError::NotReadYet { .. })
        ));
    }

    #[test]
    fn command_words_on_a_huge_count_reads_at_most_the_list() {
        // a command section of 0x4000 words, every one a burst write of 0x085 claiming 255
        // extra parameters
        let burst = 0x085 | 0xF << 16 | 0xFF << 20;
        let words: Vec<u32> = (0..0x4000)
            .map(|i| if i % 2 == 1 { burst } else { 0 })
            .collect();
        let b = testing::scene(
            0x22,
            15,
            &[],
            &testing::Scene {
                raw_commands: words,
                ..testing::Scene::default()
            },
        );
        let at = header(&b).unwrap().commands.offset as usize;
        for count in [usize::MAX, 1 << 40, 0x4000, command::MAX_WORDS + 1] {
            let (r, peak) = peak_of(|| command_words(&b, at, count, 0x085));
            assert!(r.is_err(), "{count:#x}");
            assert!(peak < 1024, "{count:#x}: {peak}");
        }
        // within the cap, the burst runs past the list
        let (r, peak) = peak_of(|| command_words(&b, at, command::MAX_WORDS, 0x085));
        assert!(r.is_err());
        assert!(
            peak <= 2 * command::MAX_WORDS * size_of::<command::CommandWord>() + 1024,
            "{peak}"
        );
        // a list of 0x100 single writes: one position each, nothing more
        let single = 0x085 | 0xF << 16;
        let words: Vec<u32> = (0..0x100)
            .map(|i| if i % 2 == 1 { single } else { i })
            .collect();
        let b = testing::scene(
            0x22,
            15,
            &[],
            &testing::Scene {
                raw_commands: words,
                ..testing::Scene::default()
            },
        );
        let at = header(&b).unwrap().commands.offset as usize;
        let (r, peak) = peak_of(|| command_words(&b, at, 0x100, 0x085));
        let r = r.unwrap();
        assert_eq!(r.len(), 0x80);
        assert!(r.iter().all(|w| w.mask == 0xF));
        assert!(
            peak <= 2 * command::MAX_WORDS * size_of::<command::CommandWord>() + 1024,
            "{peak}"
        );
    }
}
