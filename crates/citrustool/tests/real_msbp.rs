//! Opt-in: the MSBP catalogue of the unpacked ACNL project under `CITRUSTOOL_CIA_DIR` reads, and
//! its colours are those `msbp::colors` reads. Prints counts only, never names from the game.

use std::path::Path;

use citrustool_text::msbp;

#[test]
fn real_msbp_catalogue() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    let path = Path::new(&dir).join(
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs/Script/CTR_GardenPlus.msbp",
    );
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("no ACNL project in CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let catalogue = msbp::catalogue(&bytes).unwrap();
    let problems: Vec<_> = catalogue
        .problems
        .iter()
        .map(|p| {
            (
                String::from_utf8_lossy(&p.magic).into_owned(),
                p.why.clone(),
            )
        })
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let tags: usize = catalogue.groups.iter().map(|g| g.tags.len()).sum();
    let params: usize = catalogue
        .groups
        .iter()
        .flat_map(|g| &g.tags)
        .map(|t| t.params.len())
        .sum();
    eprintln!(
        "sections {}, groups {}, tags {tags}, params {params}, attributes {}, styles {}, colours {}",
        catalogue.sections.len(),
        catalogue.groups.len(),
        catalogue.attributes.len(),
        catalogue.styles.len(),
        catalogue.colors.len()
    );
    // shipped 3DS MSBPs (ACNL, HHD) hold only CLR1, CLB1 and CTI1: no tag, attribute or style
    // tables, so the catalogue has colours and nothing else
    assert!(catalogue.groups.iter().all(|g| !g.name.is_empty()));
    assert!(catalogue.sections.iter().any(|s| &s.magic == b"CTI1"));
    assert_eq!(catalogue.colors, msbp::colors(&bytes).unwrap());
}
