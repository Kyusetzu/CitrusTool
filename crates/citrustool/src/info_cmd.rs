//! `citrustool info`: the structure of a CIA or NCCH, its crypto and the state of its hashes.

use std::fmt::Display;
use std::path::Path;

use anyhow::Result;
use citrus_core::formats::exheader::CodeSegment;
use citrus_core::formats::ncch::NcchCrypto;
use citrus_core::info::{
    CciInfo, CiaInfo, ContentInfo, NcchInfo, inspect_cci, inspect_cia, inspect_ncch_file,
};
use citrus_core::io::{FileSource, ReadAt};
use citrus_core::keys::{KeyName, KeySet};
use citrus_core::reader::CiaReader;
use citrus_core::reader::signatures::{SignatureCheck, check_signatures};

use crate::front::summary::{Summary, cci_summary, cia_summary, ncch_summary};

use crate::keys_cmd::optional_keys;
use crate::open_cmd::{Opened, is_container, open_input, supported_kind};

/// `citrustool info`: prints the structure of the CIA or NCCH at `file`.
///
/// Without `keys`, the default key file is used; when it does not exist, encrypted contents are
/// shown as locked. The exit code is 0 whenever the structure can be read.
pub fn run_info(file: &Path, keys: Option<&Path>) -> Result<()> {
    // the CLI prints no summary, so it builds none
    crate::ops::print(crate::ops::Outcome {
        text: info_parts(file, keys, false)?.0,
        ..Default::default()
    })
}

/// The report `citrustool info` prints for `file`, and the summary of the same inspection (for
/// a CIA, CCI or NCCH).
pub(crate) fn info_parts(
    file: &Path,
    keys: Option<&Path>,
    summary: bool,
) -> Result<(String, Option<Summary>)> {
    let kind = supported_kind(file)?;
    if !is_container(kind) {
        crate::plain_cmd::note_unused_keys(keys, kind);
        return Ok((crate::plain_cmd::info(file, kind)?, None));
    }
    let (opened, keys) = open_input(file, || load_keys(keys), |keys| keys)?;
    if !summary {
        return Ok((render_opened(&opened, &keys), None));
    }
    Ok(inspect_opened(file, &opened, &keys, |cia| {
        check_signatures(cia, &keys).map_err(|err| format!("{err}"))
    }))
}

/// The info text of an opened container, without a summary.
fn render_opened(opened: &Opened, keys: &KeySet) -> String {
    match opened {
        Opened::Cia(cia) => render_info(&inspect_cia(cia, keys)),
        Opened::Ncch(ncch) => render_ncch_file(ncch.source().len(), &inspect_ncch_file(ncch)),
        Opened::Cci(cci) => render_cci(&inspect_cci(cci, keys)),
    }
}

/// The info text and the summary of an opened container; `signatures` checks a CIA's.
pub(crate) fn inspect_opened(
    file: &Path,
    opened: &Opened,
    keys: &KeySet,
    signatures: impl FnOnce(&CiaReader<FileSource>) -> Result<Vec<SignatureCheck>, String>,
) -> (String, Option<Summary>) {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match opened {
        Opened::Cia(cia) => {
            let info = inspect_cia(cia, keys);
            let checks = signatures(cia);
            let summary = cia_summary(&name, &info, checks.as_deref().map_err(String::as_str));
            (render_info(&info), Some(summary))
        }
        Opened::Ncch(ncch) => {
            let info = inspect_ncch_file(ncch);
            (
                render_ncch_file(ncch.source().len(), &info),
                Some(ncch_summary(&name, &info)),
            )
        }
        Opened::Cci(cci) => {
            let info = inspect_cci(cci, keys);
            (render_cci(&info), Some(cci_summary(&name, &info)))
        }
    }
}

/// The report for a game card image: header fields, then each partition. Initial data and card
/// device info are not part of [`CciInfo`], so they cannot appear.
fn render_cci(info: &CciInfo) -> String {
    let header = &info.header;
    let mut out = String::from("CCI\n");
    out += &field("Media ID", format!("{:016X}", header.media_id));
    out += &field(
        "Media type",
        match header.media_type {
            1 => "Card1".to_string(),
            2 => "Card2".to_string(),
            other => format!("unknown ({other})"),
        },
    );
    out += &field("Media size", format!("{:#X} bytes", header.media_size()));
    out += &field("Used size", format!("{:#X} bytes", header.used_end()));
    if header.media_type == 2 {
        out += &field(
            "Save area",
            format!(
                "at {:#X}",
                u64::from(header.writable_region) * header.block_size
            ),
        );
    }
    out += &field("Title version", version(header.title_version));
    if let Some(fill) = info.fill {
        out += &field("Fill byte", format!("{fill:#04X}"));
    }
    for (partition, ncch) in &info.partitions {
        out += &format!(
            "\nPartition {} ({:#X} bytes at {:#X})\n",
            partition.index, partition.size, partition.offset
        );
        match ncch {
            Err(err) => out += &field("NCCH", format!("unavailable: {err}")),
            Ok(ncch) => out += &render_ncch(ncch),
        }
    }
    out
}

/// The report for a standalone NCCH of `size` bytes.
fn render_ncch_file(size: u64, ncch: &NcchInfo) -> String {
    format!("NCCH ({size:#X} bytes)\n{}", render_ncch(ncch))
}

/// The keys to read with: see [`optional_keys`]; without them encrypted contents are shown as
/// locked.
pub(crate) fn load_keys(keys: Option<&Path>) -> Result<KeySet> {
    Ok(optional_keys(keys, false, "encrypted contents are shown as locked")?.keys)
}

/// One labelled line of the report.
pub(crate) fn field(label: &str, value: impl Display) -> String {
    format!("  {label:<18}{value}\n")
}

/// One hash check line of the report.
fn hash_line(region: impl Display, outcome: impl Display) -> String {
    format!("    {:<22}{outcome}\n", region.to_string())
}

pub(crate) fn version(v: u16) -> String {
    format!("{v} ({}.{}.{})", v >> 10, (v >> 4) & 0x3F, v & 0xF)
}

fn names(keys: &[KeyName]) -> String {
    if keys.is_empty() {
        return "none".to_string();
    }
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn placed(size: u64, offset: u64) -> String {
    format!("{size:#X} bytes at {offset:#X}")
}

fn segment(segment: &CodeSegment) -> String {
    format!(
        "{:#X} bytes at {:#X}, {:#X} pages",
        segment.size, segment.address, segment.pages
    )
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// The text report of `info`. It never contains key bytes or personal ticket fields.
fn render_info(info: &CiaInfo) -> String {
    let (header, layout) = (&info.header, &info.layout);
    let mut out = String::from("CIA\n");
    out += &field("Title ID", format!("{:016X}", info.tmd.title_id));
    out += &field("Title version", version(info.tmd.title_version));
    out += &field(
        "Certificates",
        placed(header.cert_size.into(), layout.cert_offset),
    );
    out += &field(
        "Ticket",
        placed(header.ticket_size.into(), layout.ticket_offset),
    );
    out += &field("TMD", placed(header.tmd_size.into(), layout.tmd_offset));
    out += &field(
        "Contents",
        placed(header.content_size, layout.content_offset),
    );
    out += &field(
        "Meta",
        layout.meta_offset.map_or("none".to_string(), |offset| {
            placed(header.meta_size.into(), offset)
        }),
    );

    out += "\nCertificates\n";
    for cert in &info.certificates {
        out += &field(
            &cert.subject,
            format!(
                "issued by {}, {} signature, {} key",
                cert.issuer, cert.signature_type, cert.key_type
            ),
        );
    }

    out += "\nTicket\n";
    out += &field("Issuer", &info.ticket.issuer);
    out += &field("Ticket version", version(info.ticket.ticket_version));
    out += &field("License type", info.ticket.license_type);
    out += &field(
        "Title key",
        format!("encrypted with common{}", info.ticket.common_key_index),
    );

    out += "\nTMD\n";
    out += &field("Issuer", &info.tmd.issuer);
    out += &field("Save data size", format!("{:#X}", info.tmd.save_data_size));
    out += &field("Contents", info.tmd.contents.len());

    match &info.meta {
        None => {}
        Some(Err(err)) => {
            out += &format!("\nMeta\n{}", field("Meta", format!("unavailable: {err}")))
        }
        Some(Ok(meta)) => {
            out += "\nMeta\n";
            out += &field("Core version", meta.core_version);
            out += &field("Dependencies", meta.dependencies.len());
            out += &field("Icon", yes_no(meta.has_icon));
        }
    }

    for content in &info.contents {
        out += &render_content(content);
    }
    out
}

fn render_content(content: &ContentInfo) -> String {
    let chunk = &content.content.chunk;
    let mut out = format!(
        "\nContent {:04X} (ID {:08X}, {:#X} bytes, {})\n",
        chunk.index,
        chunk.id,
        chunk.size,
        if chunk.is_encrypted() {
            "encrypted"
        } else {
            "not encrypted"
        }
    );
    match &content.ncch {
        Err(err) => out += &field("NCCH", format!("unavailable: {err}")),
        Ok(ncch) => out += &render_ncch(ncch),
    }
    out
}

fn render_ncch(ncch: &NcchInfo) -> String {
    let header = &ncch.header;
    let mut out = field(
        "Type",
        format!("{}, {}", header.kind_name(), header.content_type_name()),
    );
    out += &field("Partition ID", format!("{:016X}", header.partition_id));
    out += &field("Program ID", format!("{:016X}", header.program_id));
    out += &field("Product code", &header.product_code);
    out += &field("Maker code", &header.maker_code);
    let crypto = header.crypto();
    let stripped = if ncch.stripped {
        ", already decrypted"
    } else {
        ""
    };
    out += &field("Crypto", format!("{crypto}{stripped}"));
    out += &field(
        "Needs keys",
        match crypto.required_keys(header.program_id) {
            Ok(keys) => names(&keys),
            Err(err) => format!("unsupported: {err}"),
        },
    );
    out += &field("Missing keys", names(&ncch.missing_keys));
    if let NcchCrypto::Secure { seeded: true, .. } = crypto {
        let missing = ncch
            .missing_keys
            .iter()
            .any(|name| matches!(name, KeyName::Seed { .. }));
        out += &field(
            "Seed",
            if missing {
                "missing (seeddb.bin)"
            } else if ncch.wrong_seed {
                "wrong (the seed in seeddb.bin does not belong to this title)"
            } else {
                "present"
            },
        );
    }
    out += &field("Media unit", format!("{:#X}", header.media_unit()));
    if let Some(range) = header.exheader_region() {
        out += &field(
            "ExHeader",
            format!(
                "{:#X} bytes at {:#X}, plus a 0x400-byte access descriptor",
                header.exheader_size, range.start
            ),
        );
    }
    for (label, region) in [
        ("Plain region", header.plain),
        ("Logo", header.logo),
        ("ExeFS", header.exefs),
        ("RomFS", header.romfs),
    ] {
        if region.is_present() {
            out += &field(label, placed(region.size, region.offset));
        }
    }
    match &ncch.exheader {
        None => {}
        Some(Err(err)) => out += &field("ExHeader info", format!("unavailable: {err}")),
        Some(Ok(exheader)) => {
            out += &field("Name", &exheader.name);
            out += &field(
                "Code",
                if exheader.is_code_compressed() {
                    "compressed"
                } else {
                    "not compressed"
                },
            );
            out += &field("SD application", yes_no(exheader.is_sd_application()));
            out += &field("Remaster version", exheader.remaster_version);
            out += &field("Text", segment(&exheader.text));
            out += &field("Read-only data", segment(&exheader.rodata));
            out += &field("Data", segment(&exheader.data));
            out += &field("BSS size", format!("{:#X}", exheader.bss_size));
            out += &field("Stack size", format!("{:#X}", exheader.stack_size));
            out += &field("Save data size", format!("{:#X}", exheader.save_data_size));
            out += &field("Jump ID", format!("{:016X}", exheader.jump_id));
            out += &field("Dependencies", exheader.dependencies.len());
        }
    }
    match &ncch.exefs {
        None => {}
        Some(Err(err)) => out += &field("ExeFS files", format!("unavailable: {err}")),
        Some(Ok(exefs)) => {
            let files: Vec<String> = exefs
                .entries
                .iter()
                .map(|entry| format!("{} ({:#X} bytes)", entry.name, entry.size))
                .collect();
            out += &field("ExeFS files", files.join(", "));
        }
    }
    match &ncch.checks {
        Err(err) => out += &field("Hashes", format!("unavailable: {err}")),
        Ok(checks) => {
            out += "  Hashes\n";
            for check in checks {
                out += &hash_line(&check.region, &check.outcome);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::info::inspect_cia;
    use citrus_core::keys::{KeyKind, KeyName, KeySet};
    use citrus_core::reader::CiaReader;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{
        NcchSpec, build_ncch_spec, dummy_keys, dummy_keys_without,
    };

    fn report(keys: &KeySet) -> String {
        let all = dummy_keys();
        let cia = build_cia(&CiaSpec::sample(&all), &all);
        render_info(&inspect_cia(&CiaReader::open(&cia[..]).unwrap(), keys))
    }

    #[test]
    fn report_shows_structure_crypto_and_hashes() {
        let report = report(&dummy_keys());
        for line in [
            field("Title ID", "0004000000ABC000"),
            field("Title version", "2096 (2.3.0)"),
            field("Contents", "0x8A00 bytes at 0x3940"),
            field("Crypto", "secure, method 0x01 (7.x)"),
            field("Needs keys", "slot0x2CKeyX, slot0x25KeyX"),
            field("Missing keys", "none"),
            field("Code", "compressed"),
            field(
                "ExeFS files",
                ".code (0x5F4 bytes), banner (0x300 bytes), icon (0x36C0 bytes)",
            ),
            hash_line("ExeFS .code", "good"),
            hash_line("RomFS superblock", "good"),
        ] {
            assert!(report.contains(&line), "missing {line:?} in:\n{report}");
        }
        assert!(report.contains("Content 0001 (ID 00000001, "));
    }

    #[test]
    fn report_never_shows_keys_or_personal_ticket_fields() {
        let all = dummy_keys();
        let cia = build_cia(&CiaSpec::sample(&all), &all);
        let reader = CiaReader::open(&cia[..]).unwrap();
        let report = render_info(&inspect_cia(&reader, &all)).to_lowercase();
        let encrypted_title_key = reader
            .ticket()
            .encrypted_title_key
            .to_hex_upper()
            .to_lowercase();
        for secret in [
            "1122334455667788",
            "a1b2c3d4",
            "badf00d",
            "7e7e7e7e",
            "5a5a5a5a",
            "6b6b6b6b",
            encrypted_title_key.as_str(),
        ] {
            assert!(!report.contains(secret), "report shows a secret value");
        }
    }

    #[test]
    fn missing_method_key_shows_locked_regions() {
        let report = report(&dummy_keys_without(&[KeyName::Slot {
            slot: 0x25,
            kind: KeyKind::X,
        }]));
        assert!(report.contains(&field("Missing keys", "slot0x25KeyX")));
        assert!(report.contains(&hash_line("ExeFS .code", "locked (missing slot0x25KeyX)")));
    }

    #[test]
    fn missing_title_keys_lock_whole_contents() {
        assert!(report(&KeySet::new()).contains(&field(
            "NCCH",
            "unavailable: missing keys: slot0x3DKeyX, common0"
        )));
    }

    #[test]
    fn control_characters_in_names_are_not_printed() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.contents[0].data = build_ncch_spec(
            &NcchSpec {
                product_code: "CTR-\x1b[2J".into(),
                ..NcchSpec::sample_cxi()
            },
            &keys,
        );
        let cia = build_cia(&spec, &keys);
        let report = render_info(&inspect_cia(&CiaReader::open(&cia[..]).unwrap(), &keys));
        assert!(!report.contains('\x1b'));
        assert!(report.contains(&field("Product code", "CTR-?[2J")));
    }
}
