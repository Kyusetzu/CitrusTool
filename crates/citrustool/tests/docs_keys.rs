//! `docs/keys.md` prints the GodMode9 script in full; it must stay the script that ships.

#[test]
fn keys_guide_prints_the_shipped_gm9_script() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // a Windows checkout may turn line ends into CRLF
    let read = |p: &str| {
        std::fs::read_to_string(root.join(p))
            .unwrap()
            .replace("\r\n", "\n")
    };
    let guide = read("docs/keys.md");
    let script = read("tools/gm9/CitrusToolDump.lua");
    let start = guide.find("```lua\n").expect("a lua block") + "```lua\n".len();
    let block = &guide[start..];
    let block = &block[..block.find("```").expect("the block ends")];
    assert_eq!(
        block, script,
        "docs/keys.md's script differs from tools/gm9/CitrusToolDump.lua"
    );
}
