//! Builders for synthetic NCCH parts: ExHeader, ExeFS and whole NCCHs.

use sha2::{Digest, Sha256};

use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// A 0x800-byte ExHeader plus access descriptor with fixed, recognisable values.
pub fn build_exheader(name: &str, compressed: bool, program_id: u64) -> Vec<u8> {
    let mut exheader = vec![0u8; 0x800];
    put(&mut exheader, 0x000, name.as_bytes());
    exheader[0x00D] = 0x02 | u8::from(compressed);
    put(&mut exheader, 0x00E, &3u16.to_le_bytes());
    for (at, values) in [
        (0x010, [0x0010_0000u32, 0x10, 0xF00C]),
        (0x020, [0x0011_0000, 2, 0x1234]),
        (0x030, [0x0011_2000, 1, 0x456]),
    ] {
        for (i, value) in values.into_iter().enumerate() {
            put(&mut exheader, at + 4 * i, &value.to_le_bytes());
        }
    }
    put(&mut exheader, 0x01C, &0x4000u32.to_le_bytes());
    put(&mut exheader, 0x03C, &0x789u32.to_le_bytes());
    put(
        &mut exheader,
        0x040,
        &0x0004_0130_0000_2402u64.to_le_bytes(),
    );
    put(
        &mut exheader,
        0x048,
        &0x0004_0130_0000_1502u64.to_le_bytes(),
    );
    put(&mut exheader, 0x1C0, &0x40_0000u64.to_le_bytes());
    put(&mut exheader, 0x1C8, &program_id.to_le_bytes());
    put(&mut exheader, 0x200, &program_id.to_le_bytes());
    put(&mut exheader, 0x208, &2u32.to_le_bytes());
    exheader[0x400..].fill(0xAD);
    exheader
}

/// An ExeFS: the 0x200-byte header (files at 0x200-aligned offsets, SHA-256 of each file's exact
/// bytes at 0x1E0 - 0x20 * i), then the data, each file zero-padded to 0x200.
pub fn build_exefs(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut exefs = vec![0u8; 0x200];
    let mut offset = 0usize;
    for (i, (name, data)) in files.iter().enumerate() {
        put(&mut exefs, 0x10 * i, name.as_bytes());
        put(&mut exefs, 0x10 * i + 8, &(offset as u32).to_le_bytes());
        put(
            &mut exefs,
            0x10 * i + 12,
            &(data.len() as u32).to_le_bytes(),
        );
        put(&mut exefs, 0x1E0 - 0x20 * i, &Sha256::digest(data));
        offset += data.len().next_multiple_of(0x200);
    }
    for (_, data) in files {
        let start = exefs.len();
        exefs.extend_from_slice(data);
        exefs.resize(start + data.len().next_multiple_of(0x200), 0);
    }
    exefs
}

/// Everything a synthetic NCCH is built from.
#[derive(Debug, Clone)]
pub struct NcchSpec {
    pub key_y: [u8; 16],
    pub partition_id: u64,
    pub program_id: u64,
    pub format_version: u16,
    /// flags[3]
    pub method: u8,
    /// flags[7]
    pub other_flags: u8,
    /// flags[5]
    pub form_and_type: u8,
    /// flags[6]
    pub media_unit_log: u8,
    pub product_code: String,
    pub exheader: Option<Vec<u8>>,
    pub logo: Vec<u8>,
    pub plain: Vec<u8>,
    pub exefs_files: Vec<(String, Vec<u8>)>,
    pub romfs: Vec<u8>,
    /// The seed for flags[7] 0x20 (seed crypto); its check goes to header 0x114.
    pub seed: Option<[u8; 16]>,
}

impl NcchSpec {
    /// A 7.x CXI shaped like the test games: ExHeader, logo, plain region, ExeFS and RomFS.
    /// `.code` is 0x5F4 bytes, so its end falls inside an AES block.
    pub fn sample_cxi() -> NcchSpec {
        let id = 0x0004_0000_00AB_C000;
        NcchSpec {
            key_y: [0x5A; 16],
            partition_id: id,
            program_id: id,
            format_version: 2,
            method: 0x01,
            other_flags: 0,
            form_and_type: 0x03,
            media_unit_log: 0,
            product_code: "CTR-P-CTST".into(),
            exheader: Some(build_exheader("citrus", true, id)),
            logo: vec![0x4C; 0x2000],
            plain: vec![0x50; 0x200],
            exefs_files: vec![
                (".code".into(), (0..0x5F4).map(|i| i as u8).collect()),
                ("banner".into(), vec![0xBA; 0x300]),
                ("icon".into(), vec![0x1C; 0x36C0]),
            ],
            romfs: (0..0x400).map(|i| (i * 13) as u8).collect(),
            seed: None,
        }
    }

    /// [`NcchSpec::sample_cxi`] with a real IVFC/RomFS ([`sample_romfs_files`]). With
    /// `compressed`, the ExHeader says so and `.code` is [`crate::test_support::BLZ_VECTOR`];
    /// otherwise the ExHeader says uncompressed.
    pub fn sample_cxi_with_romfs(compressed: bool) -> NcchSpec {
        let mut spec = NcchSpec::sample_cxi();
        spec.exheader = Some(build_exheader("citrus", compressed, spec.program_id));
        if compressed {
            spec.exefs_files[0].1 = crate::test_support::BLZ_VECTOR.to_vec();
        }
        let files = crate::test_support::romfs::sample_romfs_files();
        let files: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        spec.romfs = crate::test_support::romfs::build_ivfc(
            &crate::test_support::romfs::build_romfs(&files),
        );
        spec
    }

    /// [`NcchSpec::sample_cfa`] with a real IVFC/RomFS holding `Manual.bcma`.
    pub fn sample_cfa_with_romfs() -> NcchSpec {
        let mut spec = NcchSpec::sample_cfa();
        spec.romfs = crate::test_support::romfs::build_ivfc(
            &crate::test_support::romfs::build_romfs(&[("Manual.bcma", &[0x4D; 0x300])]),
        );
        spec
    }

    /// A manual CFA: original crypto, RomFS only, partition ID different from the program ID.
    pub fn sample_cfa() -> NcchSpec {
        NcchSpec {
            key_y: [0x6B; 16],
            partition_id: 0x0005_0000_00AB_C000,
            program_id: 0x0004_0000_00AB_C000,
            format_version: 0,
            method: 0x00,
            other_flags: 0,
            form_and_type: 0x09,
            media_unit_log: 0,
            product_code: "CTR-P-CTST".into(),
            exheader: None,
            logo: vec![],
            plain: vec![],
            exefs_files: vec![],
            romfs: (0..0x600).map(|i| (i * 17) as u8).collect(),
            seed: None,
        }
    }
}

/// KeyX of slots 0x3D, 0x2C, 0x25, 0x18 and 0x1B = `[slot; 16]`; common KeyY i = `[0xC0 + i; 16]`;
/// the system fixed key `[0xF5; 16]`; the seed of title 0004000000ABC000 = [`SAMPLE_SEED`].
pub fn dummy_keys() -> KeySet {
    let mut keys = KeySet::new();
    for slot in [0x3D, 0x2C, 0x25, 0x18, 0x1B] {
        keys.insert(
            KeyName::Slot {
                slot,
                kind: KeyKind::X,
            },
            AesKey::from_bytes([slot; 16]),
        )
        .expect("valid key name");
    }
    for index in 0..6 {
        keys.insert(
            KeyName::CommonY { index },
            AesKey::from_bytes([0xC0 + index; 16]),
        )
        .expect("valid key name");
    }
    keys.insert(KeyName::FixedSystem, AesKey::from_bytes([0xF5; 16]))
        .expect("valid key name");
    keys.insert(
        KeyName::Seed {
            title_id: 0x0004_0000_00AB_C000,
        },
        AesKey::from_bytes(SAMPLE_SEED),
    )
    .expect("valid key name");
    keys
}

/// The seed of the sample title 0004000000ABC000 in [`dummy_keys`].
pub const SAMPLE_SEED: [u8; 16] = [0x5E; 16];

/// [`dummy_keys`] without the keys in `missing`.
pub fn dummy_keys_without(missing: &[KeyName]) -> KeySet {
    let mut keys = KeySet::new();
    for (name, key) in dummy_keys().iter() {
        if !missing.contains(&name) {
            keys.insert(name, key.clone()).expect("valid key name");
        }
    }
    keys
}

fn counter(partition_id: u64, kind: u8) -> [u8; 16] {
    let mut counter = [0u8; 16];
    counter[..8].copy_from_slice(&partition_id.to_be_bytes());
    counter[8] = kind;
    counter
}

fn method_slot(method: u8) -> u8 {
    match method {
        0x01 => 0x25,
        0x0A => 0x18,
        0x0B => 0x1B,
        _ => 0x2C,
    }
}

/// Builds the NCCH described by `spec`, encrypted the way Nintendo does it (see the plan).
pub fn build_ncch_spec(spec: &NcchSpec, keys: &KeySet) -> Vec<u8> {
    let unit = 0x200usize << spec.media_unit_log;
    let mut ncch = vec![0u8; 0x200];
    let region = |ncch: &mut Vec<u8>, data: &[u8], align: usize| -> (usize, usize) {
        if data.is_empty() {
            return (0, 0);
        }
        let offset = ncch.len().next_multiple_of(align);
        ncch.resize(offset, 0);
        ncch.extend_from_slice(data);
        ncch.resize(offset + data.len().next_multiple_of(unit), 0);
        (offset, ncch.len() - offset)
    };
    if let Some(exheader) = &spec.exheader {
        ncch.extend_from_slice(exheader);
    }
    let logo = region(&mut ncch, &spec.logo, unit);
    let plain = region(&mut ncch, &spec.plain, unit);
    let files: Vec<(&str, &[u8])> = spec
        .exefs_files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    let exefs_plain = if files.is_empty() {
        vec![]
    } else {
        build_exefs(&files)
    };
    let exefs = region(&mut ncch, &exefs_plain, unit);
    let romfs = region(&mut ncch, &spec.romfs, unit.max(0x1000));
    let content_len = ncch.len().next_multiple_of(unit);
    ncch.resize(content_len, 0);

    let units = |bytes: usize| ((bytes / unit) as u32).to_le_bytes();
    let hash_region = |size: usize| if size == 0 { 0 } else { unit };
    let header = &mut ncch[..0x200];
    header[..16].copy_from_slice(&spec.key_y);
    put(header, 0x100, b"NCCH");
    put(header, 0x104, &units(content_len));
    put(header, 0x108, &spec.partition_id.to_le_bytes());
    put(header, 0x110, b"01");
    put(header, 0x112, &spec.format_version.to_le_bytes());
    put(header, 0x118, &spec.program_id.to_le_bytes());
    put(header, 0x150, spec.product_code.as_bytes());
    header[0x188 + 3] = spec.method;
    header[0x188 + 4] = 1;
    header[0x188 + 5] = spec.form_and_type;
    header[0x188 + 6] = spec.media_unit_log;
    header[0x188 + 7] = spec.other_flags;
    if let Some(exheader) = &spec.exheader {
        put(header, 0x160, &Sha256::digest(&exheader[..0x400]));
        put(header, 0x180, &0x400u32.to_le_bytes());
    }
    for (at, (offset, size)) in [
        (0x190, plain),
        (0x198, logo),
        (0x1A0, exefs),
        (0x1B0, romfs),
    ] {
        put(header, at, &units(offset));
        put(header, at + 4, &units(size));
    }
    put(header, 0x1A8, &units(hash_region(exefs.1)));
    put(header, 0x1B8, &units(hash_region(romfs.1)));
    if logo.1 > 0 {
        put(header, 0x130, &Sha256::digest(&spec.logo));
    }
    if exefs.1 > 0 {
        put(
            header,
            0x1C0,
            &Sha256::digest(&exefs_plain[..unit.min(exefs_plain.len())]),
        );
    }
    if romfs.1 > 0 {
        let start = romfs.0;
        let hashed = ncch[start..start + unit].to_vec();
        put(&mut ncch[..0x200], 0x1E0, &Sha256::digest(&hashed));
    }

    if spec.other_flags & 0x04 != 0 {
        return ncch;
    }
    let key_y = AesKey::from_bytes(spec.key_y);
    let key_x = |slot| {
        keys.get(KeyName::Slot {
            slot,
            kind: KeyKind::X,
        })
        .expect("the builder needs the KeyX")
    };
    let (key0, key1) = if spec.other_flags & 0x01 != 0 {
        // fixed key: zero for applications, the system fixed key for system titles
        let key = if spec.partition_id & 0x0000_0010_0000_0000 != 0 {
            keys.get(KeyName::FixedSystem)
                .expect("the builder needs the system fixed key")
                .clone()
        } else {
            AesKey::from_bytes([0; 16])
        };
        (key.clone(), key)
    } else {
        let key1_y = if spec.other_flags & 0x20 != 0 {
            let seed = spec.seed.expect("a seeded spec needs its seed");
            let mut check = Sha256::new();
            check.update(seed);
            check.update(spec.program_id.to_le_bytes());
            let check = check.finalize();
            ncch[0x114..0x118].copy_from_slice(&check[..4]);
            let mut y = Sha256::new();
            y.update(spec.key_y);
            y.update(seed);
            let y: [u8; 32] = y.finalize().into();
            AesKey::from_bytes(y[..16].try_into().expect("16 bytes"))
        } else {
            key_y.clone()
        };
        (
            scramble(key_x(0x2C), &key_y),
            scramble(key_x(method_slot(spec.method)), &key1_y),
        )
    };
    if spec.exheader.is_some() {
        aes_ctr_apply(
            &key0,
            &counter(spec.partition_id, 1),
            &mut ncch[0x200..0xA00],
        );
    }
    if exefs.1 > 0 {
        let range = exefs.0..exefs.0 + exefs.1;
        let mut with0 = ncch[range.clone()].to_vec();
        let mut with1 = with0.clone();
        aes_ctr_apply(&key0, &counter(spec.partition_id, 2), &mut with0);
        aes_ctr_apply(&key1, &counter(spec.partition_id, 2), &mut with1);
        let mut offset = 0usize;
        for (name, data) in &spec.exefs_files {
            let start = 0x200 + offset;
            if name != "icon" && name != "banner" {
                with0[start..start + data.len()].copy_from_slice(&with1[start..start + data.len()]);
            }
            offset += data.len().next_multiple_of(0x200);
        }
        ncch[range].copy_from_slice(&with0);
    }
    if romfs.1 > 0 {
        let range = romfs.0..romfs.0 + romfs.1;
        aes_ctr_apply(&key1, &counter(spec.partition_id, 3), &mut ncch[range]);
    }
    ncch
}
