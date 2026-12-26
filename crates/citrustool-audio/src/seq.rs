//! BCSEQ: a sequence, the notes and commands the sound engine plays through a bank. DATA holds
//! one stream of commands (operands big-endian, lengths and waits as MIDI variable-length
//! numbers), LABL names places in it. This reads and lists the commands; it writes nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::AudioError;
use crate::bin::Reader;

const WHAT: &str = "BCSEQ";

/// The largest command stream read (the largest seen has 118 KB).
const MAX_STREAM: usize = 1 << 20;
/// The most labels read, and the longest name.
const MAX_LABELS: usize = 16_384;
const MAX_NAME: usize = 1024;

/// How a command's operands lie in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Nothing,
    U8,
    S8,
    U16,
    S16,
    /// A variable-length number.
    Var,
    /// A place in the stream.
    Place,
    /// A track and the place it starts at.
    Track,
    /// A variable and a number.
    Variable,
}

/// The commands but the notes (below 0x80): opcode, what it does, its operands. Two-byte
/// opcodes start with 0xF0.
const COMMANDS: &[(u16, &str, Shape)] = &[
    (0x80, "wait", Shape::Var),
    (0x81, "program", Shape::Var),
    (0x88, "start track", Shape::Track),
    (0x89, "jump to", Shape::Place),
    (0x8A, "call", Shape::Place),
    (0xB0, "ticks per quarter note", Shape::U8),
    (0xB1, "hold", Shape::U8),
    (0xB2, "one note at a time", Shape::U8),
    (0xB3, "velocity range", Shape::U8),
    (0xB4, "filter kind", Shape::U8),
    (0xB5, "filter", Shape::U8),
    (0xB6, "bank slot", Shape::U8),
    (0xBD, "modulation phase", Shape::U8),
    (0xBE, "modulation curve", Shape::U8),
    (0xBF, "front bypass", Shape::U8),
    (0xC0, "pan", Shape::U8),
    (0xC1, "volume", Shape::U8),
    (0xC2, "player volume", Shape::U8),
    (0xC3, "transpose", Shape::S8),
    (0xC4, "pitch bend", Shape::S8),
    (0xC5, "pitch bend range", Shape::U8),
    (0xC6, "priority", Shape::U8),
    (0xC7, "notes wait", Shape::U8),
    (0xC8, "tie", Shape::U8),
    (0xC9, "portamento from key", Shape::U8),
    (0xCA, "modulation depth", Shape::U8),
    (0xCB, "modulation speed", Shape::U8),
    (0xCC, "modulation kind", Shape::U8),
    (0xCD, "modulation range", Shape::U8),
    (0xCE, "portamento", Shape::U8),
    (0xCF, "portamento time", Shape::U8),
    (0xD0, "attack", Shape::U8),
    (0xD1, "decay", Shape::U8),
    (0xD2, "sustain", Shape::U8),
    (0xD3, "release", Shape::U8),
    (0xD4, "loop start", Shape::U8),
    (0xD5, "expression", Shape::U8),
    (0xD6, "print variable", Shape::U8),
    (0xD7, "surround pan", Shape::U8),
    (0xD8, "low-pass", Shape::U8),
    (0xD9, "send A", Shape::U8),
    (0xDA, "send B", Shape::U8),
    (0xDB, "main send", Shape::U8),
    (0xDC, "initial pan", Shape::U8),
    (0xDD, "mute", Shape::U8),
    (0xDE, "command 0xDE", Shape::U8),
    (0xDF, "damper", Shape::U8),
    (0xE0, "modulation delay", Shape::S16),
    (0xE1, "tempo", Shape::S16),
    (0xE3, "pitch sweep", Shape::S16),
    (0xE4, "modulation period", Shape::S16),
    (0xFB, "envelope from the bank", Shape::Nothing),
    (0xFC, "loop end", Shape::Nothing),
    (0xFD, "return", Shape::Nothing),
    (0xFE, "tracks used", Shape::U16),
    (0xFF, "end", Shape::Nothing),
    (0xF080, "=", Shape::Variable),
    (0xF081, "+=", Shape::Variable),
    (0xF082, "-=", Shape::Variable),
    (0xF083, "*=", Shape::Variable),
    (0xF084, "/=", Shape::Variable),
    (0xF085, "shifted by", Shape::Variable),
    (0xF086, "= random up to", Shape::Variable),
    (0xF087, "&=", Shape::Variable),
    (0xF088, "|=", Shape::Variable),
    (0xF089, "^=", Shape::Variable),
    (0xF08A, "= not", Shape::Variable),
    (0xF08B, "%=", Shape::Variable),
    (0xF090, "==", Shape::Variable),
    (0xF091, ">=", Shape::Variable),
    (0xF092, ">", Shape::Variable),
    (0xF093, "<=", Shape::Variable),
    (0xF094, "<", Shape::Variable),
    (0xF095, "!=", Shape::Variable),
    (0xF0E0, "call the game with", Shape::U16),
];

/// What an opcode does and its operands; `None` for one no sequence uses.
fn command(code: u16) -> Option<(&'static str, Shape)> {
    match COMMANDS.binary_search_by_key(&code, |c| c.0) {
        Ok(i) => Some((COMMANDS[i].1, COMMANDS[i].2)),
        // the settings of three more modulators, which no file seen has
        Err(_) => match code {
            0xF0A0..=0xF0B1 => Some(("modulator setting", Shape::U8)),
            0xF0E1..=0xF0E6 => Some(("modulator setting", Shape::S16)),
            _ => None,
        },
    }
}

/// A command's value: as the file says it, picked at random each time, or a variable's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Is(i32),
    Random(i16, i16),
    Variable(u8),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Value::Is(v) => write!(f, "{v}"),
            Value::Random(a, b) => write!(f, "random {a} to {b}"),
            Value::Variable(v) => write!(f, "variable {v}"),
        }
    }
}

/// One command of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// Where it starts in the stream, with its prefixes, and where the next one starts.
    pub at: u32,
    pub end: u32,
    /// The opcode (a note: its key); 0xF0xx for the two-byte ones.
    pub code: u16,
    /// A note's velocity, the track started, the variable changed.
    pub first: u8,
    /// Its last operand (a place in the stream for jumps, calls and tracks).
    pub value: Option<Value>,
    /// Runs only if the last comparison held.
    pub only_if: bool,
    /// The value is reached over this many ticks.
    pub over: Option<Value>,
}

impl Command {
    pub fn is_note(&self) -> bool {
        self.code < 0x80
    }

    /// Where a jump, a call or a track start leads.
    pub fn target(&self) -> Option<u32> {
        match (self.code, self.value) {
            (0x88..=0x8A, Some(Value::Is(v))) => u32::try_from(v).ok(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub at: u32,
}

/// A sequence: its commands in file order and its labels as the file lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    pub commands: Vec<Command>,
    pub labels: Vec<Label>,
}

/// A line of a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// A label, by its index.
    Label(usize),
    /// A command, by its index.
    Command(usize),
}

pub fn is_sequence(head: &[u8]) -> bool {
    head.starts_with(b"CSEQ")
}

/// "C4" for key 60.
pub fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 1
    )
}

/// The sequence in `b`: every command known, and every place it names the start of one.
pub fn read(b: &[u8]) -> Result<Sequence, AudioError> {
    let r = Reader::new(WHAT, b);
    if !is_sequence(b) {
        return Err(r.bad("not a sequence"));
    }
    let (at, size) = r.block(0x5000)?.ok_or_else(|| r.bad("no DATA block"))?;
    let stream = &b[at..at + size];
    if stream.len() > MAX_STREAM {
        return Err(r.bad(format!("a stream of {} bytes", stream.len())));
    }
    // it ends with the command 0xFF, then zeros up to the block's end
    let len = stream.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    let commands = commands(&r, &stream[..len])?;
    let labels = match r.block(0x5001)? {
        Some((at, size)) => labels(&Reader::new(WHAT, &b[..at + size]), at)?,
        None => Vec::new(),
    };
    let s = Sequence { commands, labels };
    for c in &s.commands {
        if let Some(to) = c.target()
            && s.find(to).is_none()
        {
            return Err(r.bad(format!(
                "the command at {:#x} leads to {to:#x}, where none starts",
                c.at
            )));
        }
    }
    if let Some(l) = s.labels.iter().find(|l| s.find(l.at).is_none()) {
        return Err(r.bad(format!(
            "the label {} names {:#x}, where no command starts",
            l.name, l.at
        )));
    }
    Ok(s)
}

fn labels(r: &Reader, at: usize) -> Result<Vec<Label>, AudioError> {
    r.table_up_to(at, MAX_LABELS)?
        .into_iter()
        .map(|e| {
            let len = r.usize(e + 8)?;
            let name = e
                .checked_add(12 + len)
                .filter(|_| len <= MAX_NAME)
                .and_then(|end| r.b.get(e + 12..end))
                .ok_or_else(|| r.bad(format!("a label's name of {len} bytes")))?;
            Ok(Label {
                name: String::from_utf8_lossy(name).into_owned(),
                at: r.u32(e + 4)?,
            })
        })
        .collect()
}

/// Reads a stream's operands one after another.
struct Stream<'a> {
    b: &'a [u8],
    at: usize,
}

impl Stream<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    fn be(&mut self, n: usize) -> Option<u32> {
        (0..n).try_fold(0u32, |v, _| Some(v << 8 | u32::from(self.u8()?)))
    }
    fn s16(&mut self) -> Option<i16> {
        Some(self.be(2)? as u16 as i16)
    }
    /// A variable-length number of at most four bytes.
    fn var(&mut self) -> Option<i32> {
        let mut v = 0;
        for _ in 0..4 {
            let b = self.u8()?;
            v = v << 7 | i32::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn command(&mut self) -> Option<Command> {
        let at = self.at as u32;
        let mut op = self.u8()?;
        let only_if = op == 0xA2;
        if only_if {
            op = self.u8()?;
        }
        let over = matches!(op, 0xA3..=0xA5).then_some(op);
        if over.is_some() {
            op = self.u8()?;
        }
        let drawn = matches!(op, 0xA0 | 0xA1).then_some(op);
        if drawn.is_some() {
            op = self.u8()?;
        }
        let code = match op {
            0xF0 => 0xF000 | u16::from(self.u8()?),
            _ => u16::from(op),
        };
        let (shape, first) = if code < 0x80 {
            (Shape::Var, self.u8()?)
        } else {
            let shape = command(code)?.1;
            let first = match shape {
                Shape::Track | Shape::Variable => self.u8()?,
                _ => 0,
            };
            (shape, first)
        };
        let value = match (drawn, shape) {
            // these prefixes stand for a value, so a command without one has none
            (Some(_), Shape::Nothing) => return None,
            (Some(0xA0), _) => Some(Value::Random(self.s16()?, self.s16()?)),
            (Some(_), _) => Some(Value::Variable(self.u8()?)),
            (None, Shape::Nothing) => None,
            (None, Shape::U8) => Some(Value::Is(self.u8()?.into())),
            (None, Shape::S8) => Some(Value::Is((self.u8()? as i8).into())),
            (None, Shape::U16) => Some(Value::Is(self.be(2)? as i32)),
            (None, Shape::S16 | Shape::Variable) => Some(Value::Is(self.s16()?.into())),
            (None, Shape::Var) => Some(Value::Is(self.var()?)),
            (None, Shape::Place | Shape::Track) => Some(Value::Is(self.be(3)? as i32)),
        };
        let over = match over {
            None => None,
            Some(0xA3) => Some(Value::Is(self.s16()?.into())),
            Some(0xA4) => Some(Value::Random(self.s16()?, self.s16()?)),
            Some(_) => Some(Value::Variable(self.u8()?)),
        };
        Some(Command {
            at,
            end: self.at as u32,
            code,
            first,
            value,
            only_if,
            over,
        })
    }
}

fn commands(r: &Reader, stream: &[u8]) -> Result<Vec<Command>, AudioError> {
    let mut s = Stream { b: stream, at: 0 };
    let mut out = Vec::new();
    while s.at < stream.len() {
        let at = s.at;
        out.push(
            s.command()
                .ok_or_else(|| r.bad(format!("no known command at {at:#x} of the stream")))?,
        );
    }
    if out.last().is_none_or(|c| c.code != 0xFF) {
        return Err(r.bad("the stream does not end with an end command"));
    }
    Ok(out)
}

impl Sequence {
    /// The command that starts at `at`.
    pub fn find(&self, at: u32) -> Option<usize> {
        self.commands.binary_search_by_key(&at, |c| c.at).ok()
    }

    /// The commands a sound that starts at `start` can run, in file order: what follows, what
    /// it jumps to and calls, and the tracks it starts.
    pub fn reached(&self, start: u32) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut open: Vec<usize> = self.find(start).into_iter().collect();
        while let Some(mut i) = open.pop() {
            while let Some(c) = self.commands.get(i) {
                if !seen.insert(i) {
                    break;
                }
                open.extend(c.target().and_then(|to| self.find(to)));
                // these go nowhere but where they lead, unless they run on a condition
                if matches!(c.code, 0x89 | 0xFD | 0xFF) && !c.only_if {
                    break;
                }
                i += 1;
            }
        }
        seen.into_iter().collect()
    }

    /// The listing of `commands` (indices in file order), each label before what it names.
    pub fn rows(&self, commands: &[usize]) -> Vec<Row> {
        let mut at: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (i, l) in self.labels.iter().enumerate() {
            at.entry(l.at).or_default().push(i);
        }
        let mut out = Vec::with_capacity(commands.len());
        for &i in commands {
            if let Some(labels) = self.commands.get(i).and_then(|c| at.get(&c.at)) {
                out.extend(labels.iter().map(|&l| Row::Label(l)));
            }
            out.push(Row::Command(i));
        }
        out
    }

    /// The listing of the whole file.
    pub fn all_rows(&self) -> Vec<Row> {
        self.rows(&(0..self.commands.len()).collect::<Vec<_>>())
    }

    /// The names of the places in the stream, for [`Sequence::text`].
    pub fn names(&self) -> HashMap<u32, &str> {
        let mut out = HashMap::new();
        for l in &self.labels {
            out.entry(l.at).or_insert(l.name.as_str());
        }
        out
    }

    /// A listing's line: "SE_JUMP:" or "  0012  note C4, velocity 100, 48 ticks".
    pub fn text(&self, row: Row, names: &HashMap<u32, &str>) -> String {
        match row {
            Row::Label(i) => format!("{}:", self.labels[i].name),
            Row::Command(i) => {
                let c = &self.commands[i];
                format!("  {:04X}  {}", c.at, words(c, names))
            }
        }
    }

    /// "3 tracks, 120 BPM, 214 commands, 96 notes" of `commands`.
    pub fn facts(&self, commands: &[usize]) -> String {
        let of = || commands.iter().filter_map(|&i| self.commands.get(i));
        let count = |n: usize, one: &str, more: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {more}"),
        };
        // the first track runs without being started
        let mut tracks: BTreeSet<u8> = of().filter(|c| c.code == 0x88).map(|c| c.first).collect();
        tracks.insert(0);
        let mut parts = vec![count(tracks.len(), "track", "tracks")];
        let tempo: Option<Value> = of().find(|c| c.code == 0xE1).and_then(|c| c.value);
        if let Some(Value::Is(bpm)) = tempo {
            parts.push(format!("{bpm} BPM"));
        }
        parts.push(count(commands.len(), "command", "commands"));
        parts.push(count(of().filter(|c| c.is_note()).count(), "note", "notes"));
        parts.join(", ")
    }
}

/// What a command says, in words.
fn words(c: &Command, names: &HashMap<u32, &str>) -> String {
    let value = c.value.map(|v| v.to_string()).unwrap_or_default();
    let place = || match c.value {
        Some(Value::Is(v)) => match names.get(&(v as u32)) {
            Some(name) => format!("{v:04X} ({name})"),
            None => format!("{v:04X}"),
        },
        _ => value.clone(),
    };
    let mut out = String::new();
    if c.only_if {
        out.push_str("if so, ");
    }
    let name = command(c.code).map_or("", |k| k.0);
    out.push_str(&match (c.code, c.value) {
        (0..=0x7F, Some(Value::Is(0))) => format!(
            "note {}, velocity {}, until the wave ends",
            key_name(c.code as u8),
            c.first
        ),
        (0..=0x7F, _) => format!(
            "note {}, velocity {}, {value} ticks",
            key_name(c.code as u8),
            c.first
        ),
        (0x80, _) => format!("wait {value} ticks"),
        (0x88, _) => format!("start track {} at {}", c.first, place()),
        (0x89 | 0x8A, _) => format!("{name} {}", place()),
        (0xD4, Some(Value::Is(0))) => "loop start, endless".into(),
        (0xD4, _) => format!("loop start, {value} times"),
        (0xE1, _) => format!("tempo {value} BPM"),
        (0xFE, Some(Value::Is(mask))) => {
            let list: Vec<String> = (0..16)
                .filter(|t| mask & (1 << t) != 0)
                .map(|t| t.to_string())
                .collect();
            format!("tracks used: {}", list.join(", "))
        }
        (0xF080..=0xF08B, _) => format!("variable {} {name} {value}", c.first),
        (0xF090..=0xF095, _) => format!("compare variable {} {name} {value}", c.first),
        (0xF0A0..=0xF0B1 | 0xF0E1..=0xF0E6, _) => {
            format!("{name} 0x{:02X} {value}", c.code & 0xFF)
        }
        (_, None) => name.to_string(),
        _ => format!("{name} {value}"),
    });
    if let Some(over) = c.over {
        out.push_str(&format!(" over {over} ticks"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cseq_bytes;

    /// Two tracks: the first starts the second, sets a tempo, plays and jumps back.
    fn stream() -> Vec<u8> {
        let mut s = vec![0xFE, 0x00, 0x03]; // 0: tracks 0 and 1
        s.extend([0x88, 1, 0, 0, 0x1D]); // 3: track 1
        s.extend([0xE1, 0, 120]); // 8: tempo
        s.extend([60, 100, 0x81, 0x40]); // B: C4, 192 ticks
        s.extend([0xA2, 0xC3, 0xFE]); // F: if so, transpose -2
        s.extend([0xA3, 0xA0, 0xC1, 0, 10, 0, 20, 0, 96]); // 12: volume, random, over 96
        s.extend([0x89, 0, 0, 0x0B]); // 1B
        s[7] = s.len() as u8;
        s.extend([0xF0, 0x80, 3, 0xFF, 0xFB]); // 1F: variable 3 = -5
        s.extend([61, 1, 0]);
        s.push(0xFF);
        s
    }

    #[test]
    fn the_commands_read_and_say_what_they_do() {
        let s = read(&cseq_bytes(&stream(), &[("SE_B", 0x1F), ("SE_A", 0)])).unwrap();
        let names = s.names();
        let lines: Vec<String> = s
            .all_rows()
            .into_iter()
            .map(|r| s.text(r, &names))
            .collect();
        assert_eq!(
            lines,
            [
                "SE_A:",
                "  0000  tracks used: 0, 1",
                "  0003  start track 1 at 001F (SE_B)",
                "  0008  tempo 120 BPM",
                "  000B  note C4, velocity 100, 192 ticks",
                "  000F  if so, transpose -2",
                "  0012  volume random 10 to 20 over 96 ticks",
                "  001B  jump to 000B",
                "SE_B:",
                "  001F  variable 3 = -5",
                "  0024  note C#4, velocity 1, until the wave ends",
                "  0027  end",
            ]
        );
        let all: Vec<usize> = (0..s.commands.len()).collect();
        assert_eq!(s.reached(0), all);
        assert_eq!(s.facts(&all), "2 tracks, 120 BPM, 10 commands, 2 notes");
        // the second sound runs its own part only
        assert_eq!(s.reached(0x1F), [7, 8, 9]);
        assert_eq!(s.facts(&s.reached(0x1F)), "1 track, 3 commands, 1 note");
        assert!(s.reached(0x20).is_empty(), "no command starts there");
    }

    #[test]
    fn the_command_table_is_sorted() {
        assert!(COMMANDS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn damaged_sequences_are_refused() {
        let good = cseq_bytes(&stream(), &[("SE_A", 0)]);
        let with = |s: Vec<u8>, labels: &[(&str, u32)]| read(&cseq_bytes(&s, labels));
        // no such command, one cut off, a jump and a label into the middle of one, no end
        assert!(with(vec![0xE2, 0xFF], &[]).is_err());
        assert!(with(vec![0xF0, 0xFF], &[]).is_err());
        assert!(with(vec![0x89, 0, 0, 1, 0xFF], &[]).is_err());
        assert!(with(vec![0xC1, 1, 0xFF], &[("X", 1)]).is_err());
        assert!(with(vec![0xC1, 1], &[]).is_err());
        assert!(with(vec![0xA0, 0xFD, 0xFF], &[]).is_err());
        assert!(with(Vec::new(), &[]).is_err());
        for cut in 0..good.len() {
            let _ = read(&good[..cut]);
        }
        for at in 0..good.len() {
            for v in [0, 1, 0x7F, 0x80, 0xFF] {
                let mut b = good.clone();
                b[at] = v;
                let _ = read(&b);
            }
        }
    }
}
