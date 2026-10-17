//! Opt-in check that the owner's `seeddb.bin` parses.
//!
//! Ignored by default. It needs the path of the file:
//!
//! ```text
//! CITRUSTOOL_SEEDDB="$HOME/.config/citrustool/seeddb.bin" \
//! cargo test -p citrustool --test seeddb_real -- --ignored --nocapture
//! ```
//!
//! The file is only read. It prints the number of seeds and nothing else: no title IDs, no seeds.

use citrus_core::keys::parse_seeddb;

#[test]
#[ignore = "needs the owner's seeddb.bin (CITRUSTOOL_SEEDDB)"]
fn owners_seeddb_parses() {
    let path = std::env::var_os("CITRUSTOOL_SEEDDB").expect("set CITRUSTOOL_SEEDDB");
    let bytes = std::fs::read(path).expect("seeddb.bin cannot be read");
    let seeds = parse_seeddb(&bytes).expect("seeddb.bin does not parse");
    assert!(!seeds.is_empty(), "seeddb.bin holds no seeds");
    let others = seeds
        .iter()
        .filter(|(title_id, _)| title_id >> 32 != 0x0004_0000)
        .count();
    assert_eq!(others, 0, "{others} seeds are not for games");
    println!("parsed {} seeds", seeds.len());
}
