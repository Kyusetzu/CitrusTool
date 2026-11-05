//! Vertex shaders (`DVLB`), loose in `.shbin` files or inside a CGFX. A listing as text and back.
//! Every instruction word splits into named fields that cover all its bits, so that the text of an
//! unchanged program assembles to the very bytes it came from. A program keeps its length, and what
//! this does not know as an instruction stays a plain word.

use crate::ModelError;

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::Export(why.into())
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Where a program lies in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    /// The `DVLB`'s start.
    pub at: usize,
    pub code: usize,
    pub words: usize,
    pub descriptors: usize,
    pub descriptor_count: usize,
    /// How many entry points it has.
    pub entries: usize,
}

fn program_at(b: &[u8], at: usize) -> Option<Program> {
    if b.get(at..at.checked_add(4)?)? != b"DVLB" {
        return None;
    }
    let entries = u32_at(b, at + 4)? as usize;
    if entries == 0 || entries > 0x400 {
        return None;
    }
    let dvlp = at.checked_add(8 + 4 * entries)?;
    if b.get(dvlp..dvlp + 4)? != b"DVLP" {
        return None;
    }
    let code = dvlp.checked_add(u32_at(b, dvlp + 8)? as usize)?;
    let words = u32_at(b, dvlp + 0xC)? as usize;
    let descriptors = dvlp.checked_add(u32_at(b, dvlp + 0x10)? as usize)?;
    let descriptor_count = u32_at(b, dvlp + 0x14)? as usize;
    let fits = |from: usize, n: usize, each: usize| {
        n.checked_mul(each)
            .and_then(|size| from.checked_add(size))
            .is_some_and(|end| end <= b.len())
    };
    (fits(code, words, 4) && fits(descriptors, descriptor_count, 8)).then_some(Program {
        at,
        code,
        words,
        descriptors,
        descriptor_count,
        entries,
    })
}

/// The programs of a file: a `.shbin`, or those inside a CGFX.
pub fn programs(b: &[u8]) -> Vec<Program> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = b
        .get(from..)
        .and_then(|rest| rest.windows(4).position(|w| w == b"DVLB"))
    {
        let at = from + i;
        match program_at(b, at) {
            Some(p) => {
                from = p.descriptors + 8 * p.descriptor_count;
                from = from.max(at + 4);
                out.push(p);
            }
            None => from = at + 4,
        }
    }
    out
}

/// A field of an instruction: its name, how it shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    Number,
    /// `o0`–`o15`, `r0`–`r15`.
    Target,
    /// `v0`–`v15`, `r0`–`r15`.
    Small,
    /// `v`, `r`, `c0`–`c95`.
    Large,
}

type Field = (&'static str, u32, u32, Show);

use Show::{Large, Number, Small, Target};

const COMMON: [Field; 5] = [
    ("dst", 25, 21, Target),
    ("idx", 20, 19, Number),
    ("src1", 18, 12, Large),
    ("src2", 11, 7, Small),
    ("desc", 6, 0, Number),
];
const INVERSE: [Field; 5] = [
    ("dst", 25, 21, Target),
    ("idx", 20, 19, Number),
    ("src1", 18, 14, Small),
    ("src2", 13, 7, Large),
    ("desc", 6, 0, Number),
];
const COMPARE: [Field; 6] = [
    ("cmpx", 26, 24, Number),
    ("cmpy", 23, 21, Number),
    ("idx", 20, 19, Number),
    ("src1", 18, 12, Large),
    ("src2", 11, 7, Small),
    ("desc", 6, 0, Number),
];
const BRANCH: [Field; 5] = [
    ("refx", 25, 25, Number),
    ("refy", 24, 24, Number),
    ("cond", 23, 22, Number),
    ("target", 21, 10, Number),
    ("count", 7, 0, Number),
];
const UNIFORM: [Field; 3] = [
    ("uniform", 25, 22, Number),
    ("target", 21, 10, Number),
    ("count", 7, 0, Number),
];
const SET_EMIT: [Field; 3] = [
    ("vertex", 25, 24, Number),
    ("prim", 23, 23, Number),
    ("winding", 22, 22, Number),
];
const MAD: [Field; 6] = [
    ("dst", 28, 24, Target),
    ("idx", 23, 22, Number),
    ("src1", 21, 17, Small),
    ("src2", 16, 10, Large),
    ("src3", 9, 5, Small),
    ("desc", 4, 0, Number),
];
const MAD_INVERSE: [Field; 6] = [
    ("dst", 28, 24, Target),
    ("idx", 23, 22, Number),
    ("src1", 21, 17, Small),
    ("src2", 16, 12, Small),
    ("src3", 11, 5, Large),
    ("desc", 4, 0, Number),
];

/// The mnemonic, how many top bits are its opcode, and its fields.
fn form(word: u32) -> Option<(&'static str, u32, &'static [Field])> {
    let op = word >> 26;
    Some(match op {
        0x00 => ("add", 6, &COMMON),
        0x01 => ("dp3", 6, &COMMON),
        0x02 => ("dp4", 6, &COMMON),
        0x03 => ("dph", 6, &COMMON),
        0x04 => ("dst", 6, &COMMON),
        0x05 => ("ex2", 6, &COMMON),
        0x06 => ("lg2", 6, &COMMON),
        0x07 => ("litp", 6, &COMMON),
        0x08 => ("mul", 6, &COMMON),
        0x09 => ("sge", 6, &COMMON),
        0x0A => ("slt", 6, &COMMON),
        0x0B => ("flr", 6, &COMMON),
        0x0C => ("max", 6, &COMMON),
        0x0D => ("min", 6, &COMMON),
        0x0E => ("rcp", 6, &COMMON),
        0x0F => ("rsq", 6, &COMMON),
        0x12 => ("mova", 6, &COMMON),
        0x13 => ("mov", 6, &COMMON),
        0x18 => ("dphi", 6, &INVERSE),
        0x19 => ("dsti", 6, &INVERSE),
        0x1A => ("sgei", 6, &INVERSE),
        0x1B => ("slti", 6, &INVERSE),
        0x20 => ("break", 6, &[]),
        0x21 => ("nop", 6, &[]),
        0x22 => ("end", 6, &[]),
        0x23 => ("breakc", 6, &BRANCH),
        0x24 => ("call", 6, &BRANCH),
        0x25 => ("callc", 6, &BRANCH),
        0x26 => ("callu", 6, &UNIFORM),
        0x27 => ("ifu", 6, &UNIFORM),
        0x28 => ("ifc", 6, &BRANCH),
        0x29 => ("loop", 6, &UNIFORM),
        0x2A => ("emit", 6, &[]),
        0x2B => ("setemit", 6, &SET_EMIT),
        0x2C => ("jmpc", 6, &BRANCH),
        0x2D => ("jmpu", 6, &UNIFORM),
        0x2E | 0x2F => ("cmp", 5, &COMPARE),
        0x30..=0x37 => ("madi", 3, &MAD_INVERSE),
        0x38..=0x3F => ("mad", 3, &MAD),
        _ => return None,
    })
}

/// The opcode bits for a mnemonic.
fn opcode_of(name: &str) -> Option<(u32, u32, &'static [Field])> {
    // the first word of each opcode decides
    for op in 0..64u32 {
        let top = op << 26;
        if let Some((n, bits, fields)) = form(top)
            && n == name
        {
            return Some((top >> (32 - bits), bits, fields));
        }
    }
    None
}

fn mask(hi: u32, lo: u32) -> u32 {
    (((1u64 << (hi - lo + 1)) - 1) as u32) << lo
}

fn show(value: u32, how: Show) -> String {
    match how {
        Number => value.to_string(),
        Target => {
            if value < 0x10 {
                format!("o{value}")
            } else {
                format!("r{}", value - 0x10)
            }
        }
        Small => {
            if value < 0x10 {
                format!("v{value}")
            } else {
                format!("r{}", value - 0x10)
            }
        }
        Large => match value {
            0..=0xF => format!("v{value}"),
            0x10..=0x1F => format!("r{}", value - 0x10),
            _ => format!("c{}", value - 0x20),
        },
    }
}

fn read_value(text: &str, how: Show) -> Option<u32> {
    let number = |t: &str| t.parse::<u32>().ok();
    match how {
        Number => number(text),
        Target => match text.split_at_checked(1)? {
            ("o", n) => number(n).filter(|&n| n < 0x10),
            ("r", n) => number(n).filter(|&n| n < 0x10).map(|n| n + 0x10),
            _ => None,
        },
        Small => match text.split_at_checked(1)? {
            ("v", n) => number(n).filter(|&n| n < 0x10),
            ("r", n) => number(n).filter(|&n| n < 0x10).map(|n| n + 0x10),
            _ => None,
        },
        Large => match text.split_at_checked(1)? {
            ("v", n) => number(n).filter(|&n| n < 0x10),
            ("r", n) => number(n).filter(|&n| n < 0x10).map(|n| n + 0x10),
            ("c", n) => number(n).filter(|&n| n < 0x60).map(|n| n + 0x20),
            _ => None,
        },
    }
}

/// One instruction as text.
pub fn disassemble(word: u32) -> String {
    let Some((name, bits, fields)) = form(word) else {
        return format!("word 0x{word:08x}");
    };
    let mut out = name.to_string();
    let mut covered = mask(31, 32 - bits);
    for &(field, hi, lo, how) in fields {
        let value = (word & mask(hi, lo)) >> lo;
        covered |= mask(hi, lo);
        out.push_str(&format!(" {field}={}", show(value, how)));
    }
    let rest = word & !covered;
    if rest != 0 {
        out.push_str(&format!(" rest=0x{rest:x}"));
    }
    out
}

/// One line of text as an instruction.
pub fn assemble(line: &str) -> Result<u32, String> {
    let mut parts = line.split_whitespace();
    let name = parts.next().ok_or("an empty line")?;
    if name == "word" {
        let text = parts.next().ok_or("word without a value")?;
        let digits = text.strip_prefix("0x").ok_or("write a word as 0x…")?;
        return u32::from_str_radix(digits, 16).map_err(|_| format!("{text} is no word"));
    }
    // `mad` and `cmp` share their opcode with neighbours: their low opcode bits are in no field
    let (opcode, bits, fields) =
        opcode_of(name).ok_or_else(|| format!("{name} is no instruction"))?;
    let mut word = opcode << (32 - bits);
    let mut seen = Vec::new();
    for part in parts {
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| format!("{part} is not field=value"))?;
        if key == "rest" {
            let digits = value
                .strip_prefix("0x")
                .ok_or_else(|| format!("{part}: write rest as 0x…"))?;
            let rest =
                u32::from_str_radix(digits, 16).map_err(|_| format!("{part} is no number"))?;
            let mut covered = mask(31, 32 - bits);
            for &(_, hi, lo, _) in fields {
                covered |= mask(hi, lo);
            }
            if rest & covered != 0 {
                return Err(format!("{part} reaches into the fields"));
            }
            word |= rest;
            continue;
        }
        let &(_, hi, lo, how) = fields
            .iter()
            .find(|f| f.0 == key)
            .ok_or_else(|| format!("{name} has no field {key}"))?;
        let v = read_value(value, how).ok_or_else(|| format!("{part}: no such value"))?;
        if v > mask(hi, lo) >> lo {
            return Err(format!("{part} does not fit"));
        }
        word |= v << lo;
        seen.push(key);
    }
    for f in fields {
        if !seen.contains(&f.0) {
            return Err(format!("{name} needs {}=", f.0));
        }
    }
    Ok(word)
}

fn swizzle(v: u32) -> String {
    (0..4)
        .map(|i| ['x', 'y', 'z', 'w'][((v >> (6 - 2 * i)) & 3) as usize])
        .collect()
}

/// A program as text: its instructions, then what its `desc` numbers stand for.
pub fn listing(b: &[u8], p: &Program) -> String {
    let mut out = String::from("code:\n");
    for i in 0..p.words {
        let word = u32_at(b, p.code + 4 * i).unwrap_or(0);
        out.push_str(&format!("{i:04}: {}\n", disassemble(word)));
    }
    out.push_str("desc:\n");
    for i in 0..p.descriptor_count {
        let at = p.descriptors + 8 * i;
        let (lo, hi) = (u32_at(b, at).unwrap_or(0), u32_at(b, at + 4).unwrap_or(0));
        let mask_text: String = "xyzw"
            .chars()
            .enumerate()
            .map(|(k, c)| if lo & (8 >> k) != 0 { c } else { '_' })
            .collect();
        out.push_str(&format!(
            "{i:04}: 0x{lo:08x} 0x{hi:08x} ; mask {mask_text} src1 {} src2 {} src3 {}\n",
            swizzle(lo >> 5),
            swizzle(lo >> 14),
            swizzle(lo >> 23),
        ));
    }
    out
}

/// Writes the listing's text back over the program: it must have as many lines of each as there are.
pub fn write_listing(b: &mut [u8], p: &Program, text: &str) -> Result<(), ModelError> {
    let mut words = Vec::new();
    let mut descriptors = Vec::new();
    let mut in_desc = false;
    for (number, raw) in text.lines().enumerate() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() || line == "code:" {
            continue;
        }
        if line == "desc:" {
            in_desc = true;
            continue;
        }
        let body = line.split_once(": ").map_or(line, |(_, b)| b);
        let at = |why: String| bad(format!("line {}: {why}", number + 1));
        if in_desc {
            let mut parts = body.split_whitespace();
            let mut value = || -> Result<u32, ModelError> {
                let t = parts
                    .next()
                    .ok_or_else(|| at("a descriptor is two words".into()))?;
                let digits = t
                    .strip_prefix("0x")
                    .ok_or_else(|| at(format!("{t}: write it as 0x…")))?;
                u32::from_str_radix(digits, 16).map_err(|_| at(format!("{t} is no word")))
            };
            descriptors.push((value()?, value()?));
        } else {
            words.push(assemble(body).map_err(at)?);
        }
    }
    if words.len() != p.words {
        return Err(bad(format!(
            "{} instructions where the program has {}: it keeps its length",
            words.len(),
            p.words
        )));
    }
    if descriptors.len() != p.descriptor_count {
        return Err(bad(format!(
            "{} descriptors where the program has {}",
            descriptors.len(),
            p.descriptor_count
        )));
    }
    for (i, w) in words.iter().enumerate() {
        let at = p.code + 4 * i;
        b[at..at + 4].copy_from_slice(&w.to_le_bytes());
    }
    for (i, (lo, hi)) in descriptors.iter().enumerate() {
        let at = p.descriptors + 8 * i;
        b[at..at + 4].copy_from_slice(&lo.to_le_bytes());
        b[at + 4..at + 8].copy_from_slice(&hi.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DVLB with one entry and these words and descriptors.
    pub(crate) fn dvlb(words: &[u32], descriptors: &[(u32, u32)]) -> Vec<u8> {
        let mut b = b"DVLB".to_vec();
        b.extend(1u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        let dvlp = b.len();
        b.extend(b"DVLP");
        b.extend(0u32.to_le_bytes());
        let code = 0x28u32;
        b.extend(code.to_le_bytes());
        b.extend((words.len() as u32).to_le_bytes());
        b.extend((code + 4 * words.len() as u32).to_le_bytes());
        b.extend((descriptors.len() as u32).to_le_bytes());
        b.resize(dvlp + code as usize, 0);
        for w in words {
            b.extend(w.to_le_bytes());
        }
        for (lo, hi) in descriptors {
            b.extend(lo.to_le_bytes());
            b.extend(hi.to_le_bytes());
        }
        b
    }

    #[test]
    fn an_instruction_shows_its_registers() {
        // mov o1 <- v2, desc 3
        let word = (0x13 << 26) | (1 << 21) | (2 << 12) | 3;
        assert_eq!(disassemble(word), "mov dst=o1 idx=0 src1=v2 src2=v0 desc=3");
        // mul r0 <- c5 * r1
        let word = (0x08 << 26) | (0x10 << 21) | (0x25 << 12) | (0x11 << 7) | 1;
        assert_eq!(disassemble(word), "mul dst=r0 idx=0 src1=c5 src2=r1 desc=1");
    }

    #[test]
    fn every_word_goes_through_text_and_back() {
        // every opcode, with its fields full, empty and mixed
        let mut seed = 0x9E37_79B9u32;
        for op in 0..64u32 {
            for filler in [0, 0x03FF_FFFF, 0x0155_5555, 0x02AA_AAAA] {
                let word = (op << 26) | filler;
                let text = disassemble(word);
                assert_eq!(assemble(&text), Ok(word), "{text}");
            }
            for _ in 0..200 {
                seed = seed.wrapping_mul(0x0100_0193) ^ (seed >> 7);
                let word = (op << 26) | (seed & 0x03FF_FFFF);
                let text = disassemble(word);
                assert_eq!(assemble(&text), Ok(word), "{text}");
            }
        }
    }

    #[test]
    fn a_listing_unchanged_writes_the_same_bytes_and_a_change_only_itself() {
        let words = [
            (0x13 << 26) | (1 << 21) | (2 << 12) | 3,
            0x22 << 26,
            0x1C << 26,
        ];
        let b = dvlb(&words, &[(0x1B | (0x1B << 5), 0xF)]);
        let p = programs(&b)[0];
        assert_eq!((p.words, p.descriptor_count, p.entries), (3, 1, 1));
        let text = listing(&b, &p);
        assert!(text.contains("word 0x70000000"), "{text}");
        let mut same = b.clone();
        write_listing(&mut same, &p, &text).unwrap();
        assert_eq!(same, b);
        let edited = text.replace("src1=v2", "src1=c7");
        write_listing(&mut same, &p, &edited).unwrap();
        assert_ne!(same, b);
        assert_eq!(b.len(), same.len());
        assert!(listing(&same, &p).contains("src1=c7"));
    }

    #[test]
    fn a_listing_that_changes_the_length_or_makes_no_sense_is_refused() {
        let words = [0x21 << 26, 0x22 << 26];
        let b = dvlb(&words, &[(0xF, 0)]);
        let p = programs(&b)[0];
        let text = listing(&b, &p);
        let mut out = b.clone();
        for wrong in [
            text.replacen("0000: nop\n", "", 1),
            text.replace("0000: nop", "0000: nop\n0000: nop"),
            text.replace("0000: nop", "0000: frobnicate"),
            text.replace("0000: nop", "0000: mov dst=x0"),
            text.replace("0000: nop", "0000: mov dst=o0"),
            text.replace(
                "0000: nop",
                "0000: mov dst=o99 idx=0 src1=v0 src2=v0 desc=0",
            ),
            text.replace("0000: nop", "0000: mov dst=o0 idx=9 src1=v0 src2=v0 desc=0"),
            text.replace("0x0000000f 0x00000000", "0x0000000f"),
        ] {
            assert!(write_listing(&mut out, &p, &wrong).is_err(), "{wrong}");
        }
        assert_eq!(out, b, "refused means untouched");
    }

    #[test]
    fn programs_are_found_inside_other_bytes() {
        let inner = dvlb(&[0x22 << 26], &[]);
        let mut b = vec![1, 2, 3, 4];
        b.extend(b"DVLBjunk");
        b.extend(&inner);
        let found = programs(&b);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].at, 12);
    }

    #[test]
    fn damaged_programs_do_not_panic() {
        let b = dvlb(&[0x22 << 26, 0x21 << 26], &[(0, 0)]);
        for at in 0..b.len() {
            let mut d = b.clone();
            d[at] ^= 0xFF;
            for p in programs(&d) {
                let _ = listing(&d, &p);
            }
        }
        for cut in 0..b.len() {
            assert!(programs(&b[..cut]).len() <= 1);
        }
    }
}
