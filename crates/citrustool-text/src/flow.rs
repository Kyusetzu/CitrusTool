//! MSBF: a conversation's flow. After a 0x20-byte header come `FLW3` and `FEN1`, each padded to 16.
//! `FLW3` holds nodes of 16 bytes and a table of branch targets; `FEN1` names the entry nodes in a
//! hash table. A node starts with its kind (1 message, 2 branch, 3 event, 4 entry, 5 join) and a
//! second byte; next +8; for a branch, its query +0xA, case count +0xC, first case in the table +0xE.
//! Changes are written in place; a new node moves only what follows the nodes.

use crate::TextError;

const WHAT: &str = "MSBF";
/// A next node or case that goes nowhere.
pub const NOWHERE: u16 = 0xFFFF;
const NODE: usize = 16;
const SECTION_HEAD: usize = 0x10;
const FILE_HEAD: usize = 0x20;

fn bad(why: impl Into<String>) -> TextError {
    TextError::format(WHAT, why.into())
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, TextError> {
    b.get(at..at.saturating_add(2))
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| bad("the file ends early"))
}

fn u32_at(b: &[u8], at: usize) -> Result<usize, TextError> {
    b.get(at..at.saturating_add(4))
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
        .ok_or_else(|| bad("the file ends early"))
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Message,
    Branch,
    Event,
    Entry,
    Join,
    Other(u8),
}

impl Kind {
    pub fn of(v: u8) -> Kind {
        match v {
            1 => Kind::Message,
            2 => Kind::Branch,
            3 => Kind::Event,
            4 => Kind::Entry,
            5 => Kind::Join,
            other => Kind::Other(other),
        }
    }

    pub fn number(self) -> u8 {
        match self {
            Kind::Message => 1,
            Kind::Branch => 2,
            Kind::Event => 3,
            Kind::Entry => 4,
            Kind::Join => 5,
            Kind::Other(v) => v,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Branch => "branch",
            Kind::Event => "event",
            Kind::Entry => "entry",
            Kind::Join => "join",
            Kind::Other(_) => "other",
        }
    }
}

/// A node as the file holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub kind: Kind,
    /// The kind's second byte.
    pub variant: u8,
    /// Two values at +4 and +6: an event's or a query's parameters.
    pub params: [u16; 2],
    pub next: u16,
    /// +0xA: a message's file, a query, an event.
    pub a: u16,
    /// +0xC: a message's number, a branch's case count.
    pub b: u16,
    /// +0xE: a branch's first case.
    pub c: u16,
}

/// A flow as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    /// The entry nodes' names and nodes, by name.
    pub entries: Vec<(String, u16)>,
    pub nodes: Vec<Node>,
    /// The table of branch targets.
    pub cases: Vec<u16>,
}

impl Flow {
    /// A branch's targets; empty for any other node.
    pub fn cases_of(&self, node: usize) -> &[u16] {
        match self.nodes.get(node) {
            Some(n) if n.kind == Kind::Branch => {
                let from = usize::from(n.c);
                self.cases
                    .get(from..from + usize::from(n.b))
                    .unwrap_or_default()
            }
            _ => &[],
        }
    }

    /// The node's way on: next, or a branch's cases.
    pub fn targets(&self, node: usize) -> Vec<u16> {
        match self.nodes.get(node) {
            Some(n) if n.kind == Kind::Branch => self.cases_of(node).to_vec(),
            Some(n) if n.next != NOWHERE => vec![n.next],
            _ => Vec::new(),
        }
    }
}

struct Place {
    /// `FLW3`'s start.
    flow: usize,
    nodes: usize,
    cases: usize,
}

/// Where the flow's section lies.
fn place(b: &[u8]) -> Result<Place, TextError> {
    if b.get(..8) != Some(b"MsgFlwBn".as_slice()) {
        return Err(bad("no MsgFlwBn header"));
    }
    if b.get(8..10) != Some([0xFF, 0xFE].as_slice()) {
        return Err(TextError::Unsupported("a big-endian MSBF".into()));
    }
    let mut at = FILE_HEAD;
    for _ in 0..u16_at(b, 0xE)? {
        let size = u32_at(b, at + 4)?;
        if b.get(at..at + 4) == Some(b"FLW3".as_slice()) {
            let body = at + SECTION_HEAD;
            let nodes = usize::from(u16_at(b, body)?);
            let cases = usize::from(u16_at(b, body + 2)?);
            if SECTION_HEAD + nodes * NODE + cases * 2 > size || at.saturating_add(size) > b.len() {
                return Err(bad("a flow larger than its section"));
            }
            return Ok(Place {
                flow: at,
                nodes,
                cases,
            });
        }
        at = at
            .checked_add(SECTION_HEAD)
            .and_then(|a| a.checked_add(size))
            .ok_or_else(|| bad("a section too large"))?
            .next_multiple_of(16);
    }
    Err(bad("no FLW3 section"))
}

fn node_at(p: &Place, index: usize) -> usize {
    p.flow + SECTION_HEAD + SECTION_HEAD + NODE * index
}

fn case_at(p: &Place, index: usize) -> usize {
    p.flow + SECTION_HEAD + SECTION_HEAD + NODE * p.nodes + 2 * index
}

fn entries(b: &[u8]) -> Result<Vec<(String, u16)>, TextError> {
    let mut at = FILE_HEAD;
    let mut out = Vec::new();
    for _ in 0..u16_at(b, 0xE)? {
        let size = u32_at(b, at + 4)?;
        if b.get(at..at + 4) == Some(b"FEN1".as_slice()) {
            let body = at + SECTION_HEAD;
            let buckets = u32_at(b, body)?;
            if buckets > size / 8 {
                return Err(bad("a name table larger than its section"));
            }
            for k in 0..buckets {
                let count = u32_at(b, body + 4 + 8 * k)?;
                let mut p = body + u32_at(b, body + 8 + 8 * k)?;
                for _ in 0..count.min(size) {
                    let len = usize::from(*b.get(p).ok_or_else(|| bad("the file ends early"))?);
                    let name = b
                        .get(p + 1..p + 1 + len)
                        .ok_or_else(|| bad("the file ends early"))?;
                    let node = u32_at(b, p + 1 + len)?;
                    let node =
                        u16::try_from(node).map_err(|_| bad("a name for no node there is"))?;
                    out.push((String::from_utf8_lossy(name).into_owned(), node));
                    p += 1 + len + 4;
                }
            }
        }
        at = at
            .checked_add(SECTION_HEAD)
            .and_then(|a| a.checked_add(size))
            .ok_or_else(|| bad("a section too large"))?
            .next_multiple_of(16);
    }
    out.sort();
    Ok(out)
}

/// Reads an MSBF.
pub fn read(b: &[u8]) -> Result<Flow, TextError> {
    let p = place(b)?;
    let mut nodes = Vec::with_capacity(p.nodes);
    for i in 0..p.nodes {
        let at = node_at(&p, i);
        let head = u16_at(b, at)?;
        nodes.push(Node {
            kind: Kind::of(head as u8),
            variant: (head >> 8) as u8,
            params: [u16_at(b, at + 4)?, u16_at(b, at + 6)?],
            next: u16_at(b, at + 8)?,
            a: u16_at(b, at + 0xA)?,
            b: u16_at(b, at + 0xC)?,
            c: u16_at(b, at + 0xE)?,
        });
    }
    let mut cases = Vec::with_capacity(p.cases);
    for i in 0..p.cases {
        cases.push(u16_at(b, case_at(&p, i))?);
    }
    Ok(Flow {
        entries: entries(b)?,
        nodes,
        cases,
    })
}

fn put(b: &mut [u8], at: usize, v: u16) -> Result<(), TextError> {
    b.get_mut(at..at + 2)
        .ok_or_else(|| bad("a field outside the file"))?
        .copy_from_slice(&v.to_le_bytes());
    Ok(())
}

fn target_ok(p: &Place, target: u16) -> Result<(), TextError> {
    if target != NOWHERE && usize::from(target) >= p.nodes {
        return Err(bad(format!(
            "node {target} does not exist: the flow has {}",
            p.nodes
        )));
    }
    Ok(())
}

/// A change to a flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowEdit {
    /// Where a node goes on to.
    Next { node: usize, target: u16 },
    /// Where one of a branch's cases goes.
    Case {
        node: usize,
        case: usize,
        target: u16,
    },
    /// A node's parameters; on a branch, its case fields stay as they are.
    Values {
        node: usize,
        params: [u16; 2],
        a: u16,
        b: u16,
        c: u16,
    },
}

/// The file with `edits` written; nothing but those fields changes.
pub fn apply(bytes: &[u8], edits: &[FlowEdit]) -> Result<Vec<u8>, TextError> {
    let p = place(bytes)?;
    let flow = read(bytes)?;
    let mut out = bytes.to_vec();
    let node = |n: usize| {
        flow.nodes
            .get(n)
            .ok_or_else(|| bad(format!("node {n} does not exist")))
    };
    for edit in edits {
        match *edit {
            FlowEdit::Next { node: n, target } => {
                if node(n)?.kind == Kind::Branch {
                    return Err(bad(format!(
                        "node {n} is a branch: it goes on by its cases"
                    )));
                }
                target_ok(&p, target)?;
                put(&mut out, node_at(&p, n) + 8, target)?;
            }
            FlowEdit::Case {
                node: n,
                case,
                target,
            } => {
                let this = node(n)?;
                let place = usize::from(this.c) + case;
                if this.kind != Kind::Branch || case >= usize::from(this.b) || place >= p.cases {
                    return Err(bad(format!("node {n} has no case {case}")));
                }
                target_ok(&p, target)?;
                put(&mut out, case_at(&p, place), target)?;
            }
            FlowEdit::Values {
                node: n,
                params,
                a,
                b,
                c,
            } => {
                let this = node(n)?;
                let at = node_at(&p, n);
                put(&mut out, at + 4, params[0])?;
                put(&mut out, at + 6, params[1])?;
                put(&mut out, at + 0xA, a)?;
                if this.kind == Kind::Branch {
                    if (b, c) != (this.b, this.c) {
                        return Err(bad(format!(
                            "node {n} is a branch: its cases change one by one"
                        )));
                    }
                } else {
                    put(&mut out, at + 0xC, b)?;
                    put(&mut out, at + 0xE, c)?;
                }
            }
        }
    }
    Ok(out)
}

/// The file with a new node at the end of the nodes, its number being the old count. A branch brings
/// its cases, which go at the end of the table; `node.b` and `node.c` are set for them. It is reached
/// only when another node is pointed at it.
pub fn add_node(bytes: &[u8], node: &Node, cases: &[u16]) -> Result<Vec<u8>, TextError> {
    let p = place(bytes)?;
    if node.kind != Kind::Branch && !cases.is_empty() {
        return Err(bad("only a branch has cases"));
    }
    let count = p.nodes + 1;
    let number = u16::try_from(p.nodes).map_err(|_| bad("too many nodes"))?;
    let new_cases = p.cases + cases.len();
    if count > usize::from(NOWHERE) || new_cases > usize::from(NOWHERE) {
        return Err(bad("too many nodes"));
    }
    let known = |t: u16| t == NOWHERE || usize::from(t) < count;
    if !known(node.next) || !cases.iter().all(|&t| known(t)) {
        return Err(bad("a new node pointing at a node that does not exist"));
    }
    let flow_size = u32_at(bytes, p.flow + 4)?;
    let section_end = p.flow + SECTION_HEAD + flow_size;
    let next_section = section_end.next_multiple_of(16);
    let tail = bytes
        .get(next_section..)
        .ok_or_else(|| bad("the file ends early"))?;
    let (b, c) = if node.kind == Kind::Branch {
        (
            u16::try_from(cases.len()).map_err(|_| bad("too many cases"))?,
            u16::try_from(p.cases).map_err(|_| bad("too many cases"))?,
        )
    } else {
        (node.b, node.c)
    };
    let mut out = bytes[..node_at(&p, p.nodes)].to_vec();
    out.extend_from_slice(&[node.kind.number(), node.variant, 0, 0]);
    for v in [node.params[0], node.params[1], node.next, node.a, b, c] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let table = bytes
        .get(case_at(&p, 0)..case_at(&p, p.cases))
        .ok_or_else(|| bad("the file ends early"))?;
    out.extend_from_slice(table);
    for t in cases {
        out.extend_from_slice(&t.to_le_bytes());
    }
    let size = SECTION_HEAD + count * NODE + new_cases * 2;
    let pad = bytes.get(section_end).copied().unwrap_or(0xAB);
    out.resize((p.flow + SECTION_HEAD + size).next_multiple_of(16), pad);
    out.extend_from_slice(tail);
    let total = u32::try_from(out.len()).map_err(|_| bad("a flow too large"))?;
    let size = u32::try_from(size).map_err(|_| bad("a flow too large"))?;
    out[p.flow + 4..p.flow + 8].copy_from_slice(&size.to_le_bytes());
    put(&mut out, p.flow + SECTION_HEAD, number + 1)?;
    put(
        &mut out,
        p.flow + SECTION_HEAD + 2,
        u16::try_from(new_cases).map_err(|_| bad("too many cases"))?,
    )?;
    out[0x12..0x16].copy_from_slice(&total.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::flow_bytes;

    fn sample() -> Vec<u8> {
        flow_bytes(
            &[
                // an entry on to a branch, its two ways to a message and an event
                ([4, 0xFF], [0, 0], 1, [0, 0, 0]),
                ([2, 5], [1, 2], NOWHERE, [9, 2, 0]),
                ([1, 0xFF], [0, 0], 3, [7, 8, 0]),
                ([3, 0], [5, 6], NOWHERE, [4, 0, 0]),
            ],
            &[2, 3],
            &[("start", 0)],
        )
    }

    #[test]
    fn a_flow_reads_with_its_entries_and_ways() {
        let f = read(&sample()).unwrap();
        assert_eq!(f.entries, [("start".to_string(), 0)]);
        assert_eq!(f.nodes[0].kind, Kind::Entry);
        assert_eq!(f.nodes[1].variant, 5);
        assert_eq!(f.cases_of(1), [2, 3]);
        assert_eq!(f.targets(0), [1]);
        assert_eq!(f.targets(1), [2, 3]);
        assert_eq!(f.targets(3), Vec::<u16>::new());
        assert_eq!((f.nodes[2].a, f.nodes[2].b), (7, 8));
    }

    #[test]
    fn edits_change_only_their_fields() {
        let b = sample();
        let new = apply(
            &b,
            &[
                FlowEdit::Next {
                    node: 2,
                    target: NOWHERE,
                },
                FlowEdit::Case {
                    node: 1,
                    case: 1,
                    target: 0,
                },
            ],
        )
        .unwrap();
        assert_eq!(new.len(), b.len());
        assert_eq!(b.iter().zip(&new).filter(|(x, y)| x != y).count(), 3);
        let f = read(&new).unwrap();
        assert_eq!(f.nodes[2].next, NOWHERE);
        assert_eq!(f.cases_of(1), [2, 0]);
        // and back
        let back = apply(
            &new,
            &[
                FlowEdit::Next { node: 2, target: 3 },
                FlowEdit::Case {
                    node: 1,
                    case: 1,
                    target: 3,
                },
            ],
        )
        .unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn values_are_written_and_a_branchs_cases_are_kept() {
        let b = sample();
        let new = apply(
            &b,
            &[FlowEdit::Values {
                node: 3,
                params: [1, 2],
                a: 3,
                b: 4,
                c: 5,
            }],
        )
        .unwrap();
        let n = &read(&new).unwrap().nodes[3];
        assert_eq!((n.params, n.a, n.b, n.c), ([1, 2], 3, 4, 5));
        let edit = FlowEdit::Values {
            node: 1,
            params: [0, 0],
            a: 0,
            b: 9,
            c: 0,
        };
        assert!(apply(&b, &[edit]).is_err());
    }

    #[test]
    fn what_points_at_nothing_is_refused() {
        let b = sample();
        for edit in [
            FlowEdit::Next { node: 0, target: 4 },
            FlowEdit::Next { node: 9, target: 0 },
            FlowEdit::Next { node: 1, target: 0 },
            FlowEdit::Case {
                node: 1,
                case: 0,
                target: 4,
            },
            FlowEdit::Case {
                node: 1,
                case: 2,
                target: 0,
            },
            FlowEdit::Case {
                node: 0,
                case: 0,
                target: 0,
            },
        ] {
            assert!(apply(&b, &[edit]).is_err(), "{edit:?}");
        }
    }

    fn event(next: u16) -> Node {
        Node {
            kind: Kind::Event,
            variant: 0,
            params: [1, 2],
            next,
            a: 3,
            b: 4,
            c: 5,
        }
    }

    #[test]
    fn a_new_node_keeps_everything_else_and_can_be_pointed_at() {
        let b = sample();
        let new = add_node(&b, &event(3), &[]).unwrap();
        let f = read(&new).unwrap();
        assert_eq!(f.nodes.len(), 5);
        assert_eq!(f.nodes[4], event(3));
        let old = read(&b).unwrap();
        assert_eq!(f.nodes[..4], old.nodes[..]);
        assert_eq!(f.cases, old.cases);
        assert_eq!(f.entries, old.entries);
        assert_eq!(u32_at(&new, 0x12).unwrap(), new.len());
        assert!(apply(&new, &[FlowEdit::Next { node: 3, target: 4 }]).is_ok());
    }

    #[test]
    fn a_new_branch_brings_its_cases() {
        let b = sample();
        let mut n = event(NOWHERE);
        n.kind = Kind::Branch;
        let new = add_node(&b, &n, &[0, 4]).unwrap();
        let f = read(&new).unwrap();
        assert_eq!(f.cases_of(4), [0, 4]);
        assert_eq!(f.cases_of(1), [2, 3]);
        assert!(add_node(&b, &event(9), &[]).is_err(), "points at nothing");
        assert!(add_node(&b, &event(0), &[1]).is_err(), "cases on an event");
    }

    #[test]
    fn damaged_flows_are_errors_not_panics() {
        let b = sample();
        for cut in 0..b.len() {
            let _ = read(&b[..cut]);
        }
        for at in 0..b.len() {
            for flip in [0xFF, 0x80] {
                let mut d = b.clone();
                d[at] ^= flip;
                if let Ok(f) = read(&d) {
                    for n in 0..f.nodes.len() {
                        let _ = f.targets(n);
                    }
                }
                let _ = add_node(&d, &event(0), &[]);
                let _ = apply(&d, &[FlowEdit::Next { node: 0, target: 0 }]);
            }
        }
        assert!(read(&b[..0x10]).is_err());
    }

    #[test]
    fn a_case_outside_the_table_is_refused_even_when_the_branch_says_it_has_it() {
        let mut b = sample();
        // the branch claims more cases than the table holds
        let f = place(&b).unwrap();
        let at = node_at(&f, 1);
        b[at + 0xC..at + 0xE].copy_from_slice(&9u16.to_le_bytes());
        let before = b.clone();
        let edit = FlowEdit::Case {
            node: 1,
            case: 5,
            target: 0,
        };
        assert!(apply(&b, &[edit]).is_err());
        assert_eq!(b, before);
    }
}
