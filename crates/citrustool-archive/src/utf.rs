//! CRI's `@UTF` tables: the big-endian column tables CPK headers, their file tables and ACB cue
//! sheets are made of.
//!
//! A table is `@UTF`, a u32 size of what follows, then (offsets from byte 8, the end of the size):
//! a u16 kept as it is, a u16 rows offset, u32 strings offset, u32 data offset, u32 table name
//! (an offset into the strings), u16 column count, u16 row length and u32 row count. The column
//! definitions follow at 0x20: a flags byte (storage in the high nibble: 0x10 zero, 0x30 constant,
//! 0x50 per row; type in the low nibble), a u32 name offset and, for a constant, its value. A
//! per-row cell lies in each row in column order. Strings are offsets into the string pool, ending
//! at a NUL before the data pool; data cells are a u32 offset into the data pool and a u32 length.
//!
//! The reader bounds every offset by the table: the columns end before the rows, the rows before
//! the strings, the strings before the data, the data within the size. A cell outside its pool
//! reads as no value. Writes change one fixed-width integer cell in place ([`Table::set_uint`]),
//! so a table never moves or grows. An XOR-encrypted table (CRI's keystream over the whole table)
//! is told by [`is_encrypted`] and refused with that reason.

use std::ops::Range;

use crate::ArchiveError;

const WHAT: &str = "@UTF table";

/// The magic every table starts with.
pub const MAGIC: &[u8; 4] = b"@UTF";

/// Where the column definitions start, from the table's first byte.
pub const COLUMNS: usize = 0x20;

/// The most rows a table may have: far more than CPKs keep (about 2,400), and a bound for a
/// row length of 0.
pub const MAX_ROWS: u32 = 1 << 20;

/// Where a column keeps its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// No value stored: it reads as zero (an empty string, no data).
    Zero,
    /// One value for every row, in the column's definition.
    Constant,
    /// A value in each row.
    PerRow,
}

/// A column's type (the low nibble of its flags, 0 to 0xB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    U8,
    S8,
    U16,
    S16,
    U32,
    S32,
    U64,
    S64,
    F32,
    /// Type 9: read as an 8-byte double; no table in the samples has one.
    F64,
    /// A u32 offset into the string pool.
    Str,
    /// A u32 offset into the data pool and a u32 length.
    Data,
}

impl Type {
    fn of(nibble: u8) -> Option<Type> {
        Some(match nibble {
            0 => Type::U8,
            1 => Type::S8,
            2 => Type::U16,
            3 => Type::S16,
            4 => Type::U32,
            5 => Type::S32,
            6 => Type::U64,
            7 => Type::S64,
            8 => Type::F32,
            9 => Type::F64,
            0xA => Type::Str,
            0xB => Type::Data,
            _ => return None,
        })
    }

    fn nibble(self) -> u8 {
        self as u8
    }

    /// The bytes one value takes.
    pub fn width(self) -> usize {
        match self {
            Type::U8 | Type::S8 => 1,
            Type::U16 | Type::S16 => 2,
            Type::U32 | Type::S32 | Type::F32 | Type::Str => 4,
            Type::U64 | Type::S64 | Type::F64 | Type::Data => 8,
        }
    }

    fn signed(self) -> bool {
        matches!(self, Type::S8 | Type::S16 | Type::S32 | Type::S64)
    }

    fn integer(self) -> bool {
        !matches!(self, Type::F32 | Type::F64 | Type::Str | Type::Data)
    }
}

/// One column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub storage: Storage,
    pub ty: Type,
    /// Where its value lies: a constant's in the definition, a per-row cell's offset in the row.
    at: usize,
}

/// A table's layout, read by [`read`]; the bytes stay the caller's. Every offset is from the
/// table's first byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub rows: u32,
    row_len: usize,
    rows_at: usize,
    strings: Range<usize>,
    data: Range<usize>,
}

/// One value read.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A column of zero storage.
    Zero,
    Uint(u64),
    Int(i64),
    Float(f64),
    Str(String),
    /// Where the data lies, from the table's first byte.
    Data(Range<usize>),
}

fn be(b: &[u8], at: usize, n: usize) -> Option<u64> {
    let s = b.get(at..at.checked_add(n)?)?;
    Some(s.iter().fold(0u64, |v, &c| v << 8 | u64::from(c)))
}

/// The keystream CRI encrypts tables with, over `b`: each byte XORed with a multiplier that
/// starts at 0x5F and is multiplied by 0x15 (mod 256) after every byte. Its own inverse.
pub fn xor(b: &[u8]) -> Vec<u8> {
    let mut m = 0x5Fu8;
    b.iter()
        .map(|&c| {
            let x = c ^ m;
            m = m.wrapping_mul(0x15);
            x
        })
        .collect()
}

/// Whether `b` starts as an XOR-encrypted table ([`xor`] makes its first bytes `@UTF`).
pub fn is_encrypted(b: &[u8]) -> bool {
    b.len() >= 4 && xor(&b[..4]) == MAGIC
}

/// Whether `head`, the first bytes of a file, starts a table by its header alone: the magic, and
/// a size whose rows, strings and data offsets lie in order within it.
pub fn looks_utf(head: &[u8]) -> bool {
    header(head).is_some()
}

/// The header fields of the table starting `b`: size, rows, strings, data, name, columns, row
/// length, rows (offsets from the first byte), checked in order.
fn header(b: &[u8]) -> Option<[usize; 8]> {
    if !b.starts_with(MAGIC) {
        return None;
    }
    let f = |at: usize, n: usize| be(b, at, n).map(|v| v as usize);
    let size = f(4, 4)?.checked_add(8)?;
    let (rows_at, strings, data) = (f(10, 2)? + 8, f(12, 4)? + 8, f(16, 4)? + 8);
    let (name, columns, row_len, rows) = (f(20, 4)?, f(24, 2)?, f(26, 2)?, f(28, 4)?);
    let fits = COLUMNS + 5 * columns <= rows_at
        && rows_at <= strings
        && strings <= data
        && data <= size
        && rows as u32 <= MAX_ROWS
        && rows.checked_mul(row_len)? <= strings - rows_at;
    fits.then_some([size, rows_at, strings, data, name, columns, row_len, rows])
}

/// The table at the start of `b`, its layout checked against its size and `b`.
pub fn read(b: &[u8]) -> Result<Table, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why.to_string());
    if is_encrypted(b) {
        return Err(bad(
            "the table is encrypted (XOR); encrypted tables are not supported",
        ));
    }
    if !b.starts_with(MAGIC) {
        return Err(bad("no @UTF magic"));
    }
    let [size, rows_at, strings, data, name, count, row_len, rows] =
        header(b).ok_or_else(|| bad("a header outside the table"))?;
    if size > b.len() {
        return Err(bad("the table runs past its file"));
    }
    let pool = strings..data;
    let string = |o: usize| text(b, &pool, o);
    let mut columns = Vec::with_capacity(count.min((rows_at - COLUMNS) / 5));
    let (mut at, mut in_row) = (COLUMNS, 0usize);
    for _ in 0..count {
        let flags = *b.get(at).ok_or_else(|| bad("columns past the rows"))?;
        let ty = Type::of(flags & 0x0F).ok_or_else(|| bad("a column of unknown type"))?;
        let storage = match flags & 0xF0 {
            0x10 => Storage::Zero,
            0x30 => Storage::Constant,
            0x50 => Storage::PerRow,
            _ => return Err(bad("a column of unknown storage")),
        };
        let name = be(b, at + 1, 4)
            .and_then(|o| string(o as usize))
            .ok_or_else(|| bad("a column name outside the strings"))?;
        at += 5;
        let place = match storage {
            Storage::Zero => 0,
            Storage::Constant => {
                at += ty.width();
                at - ty.width()
            }
            Storage::PerRow => {
                in_row += ty.width();
                in_row - ty.width()
            }
        };
        if at > rows_at || in_row > row_len {
            return Err(bad("the columns do not fit their place"));
        }
        columns.push(Column {
            name,
            storage,
            ty,
            at: place,
        });
    }
    let name = string(name).ok_or_else(|| bad("a table name outside the strings"))?;
    Ok(Table {
        name,
        columns,
        rows: rows as u32,
        row_len,
        rows_at,
        strings: pool,
        data: data..size,
    })
}

/// The NUL-ended string at `o` in the pool `pool` of `b`.
fn text(b: &[u8], pool: &Range<usize>, o: usize) -> Option<String> {
    let start = pool.start.checked_add(o)?;
    let s = b.get(start..pool.end)?;
    let n = s.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&s[..n]).into_owned())
}

impl Table {
    /// The table's length: its size field and the 8 bytes before it.
    pub fn len(&self) -> usize {
        self.data.end
    }

    /// Whether the table has no rows.
    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }

    /// The column called `name`.
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.name == name)
    }

    /// Where the value of `name` in `row` lies (from the table's first byte): a per-row cell, or
    /// a constant's value; none for a column of zero storage, no such column or row.
    pub fn cell(&self, row: usize, name: &str) -> Option<Range<usize>> {
        if row >= self.rows as usize {
            return None;
        }
        let c = self.column(name)?;
        let at = match c.storage {
            Storage::Zero => return None,
            Storage::Constant => c.at,
            Storage::PerRow => self.rows_at + row * self.row_len + c.at,
        };
        Some(at..at + c.ty.width())
    }

    /// The value of `name` in `row` of the table bytes `b`: none for no such column or row, or a
    /// string or data cell outside its pool.
    pub fn get(&self, b: &[u8], row: usize, name: &str) -> Option<Value> {
        if row >= self.rows as usize {
            return None;
        }
        let c = self.column(name)?;
        if c.storage == Storage::Zero {
            return Some(Value::Zero);
        }
        let r = self.cell(row, name)?;
        let v = be(b, r.start, c.ty.width())?;
        let w = c.ty.width() * 8;
        Some(match c.ty {
            Type::F32 => Value::Float(f64::from(f32::from_bits(v as u32))),
            Type::F64 => Value::Float(f64::from_bits(v)),
            Type::Str => Value::Str(text(b, &self.strings, v as usize)?),
            Type::Data => {
                let (o, n) = ((v >> 32) as usize, (v & 0xFFFF_FFFF) as usize);
                let start = self.data.start.checked_add(o)?;
                let end = start.checked_add(n)?;
                (end <= self.data.end).then_some(())?;
                Value::Data(start..end)
            }
            t if t.signed() => Value::Int(((v << (64 - w)) as i64) >> (64 - w)),
            _ => Value::Uint(v),
        })
    }

    /// The integer column `name` when it stores a value in each row: a size table's cells must
    /// be its own per row (a constant would be shared by all rows, and rows of no length could
    /// claim a million rows in a few bytes). Looked up once, for [`Self::row_uint`].
    pub fn per_row(&self, name: &str) -> Option<&Column> {
        self.column(name)
            .filter(|c| c.storage == Storage::PerRow && c.ty.integer())
    }

    /// The integer column `name`, of any storage: for a table of one row, where a constant is
    /// that row's own.
    pub fn integer(&self, name: &str) -> Option<&Column> {
        self.column(name).filter(|c| c.ty.integer())
    }

    /// Where the value of the column `c` (found once, by [`Self::per_row`] or [`Self::integer`])
    /// in `row` lies: a per-row cell or a constant's value; none for zero storage or no such row.
    pub fn row_cell(&self, c: &Column, row: usize) -> Option<Range<usize>> {
        if row >= self.rows as usize {
            return None;
        }
        let at = match c.storage {
            Storage::Zero => return None,
            Storage::Constant => c.at,
            Storage::PerRow => self.rows_at + row * self.row_len + c.at,
        };
        Some(at..at + c.ty.width())
    }

    /// The integer of the column `c` in `row` of the table bytes `b`, as its bits (zero storage
    /// reads 0).
    pub fn row_uint(&self, b: &[u8], c: &Column, row: usize) -> Option<u64> {
        if c.storage == Storage::Zero {
            return (row < self.rows as usize).then_some(0);
        }
        let r = self.row_cell(c, row)?;
        be(b, r.start, c.ty.width())
    }

    /// An integer value of `name` in `row` (a zero column reads 0; a signed one as its bits).
    pub fn uint(&self, b: &[u8], row: usize, name: &str) -> Option<u64> {
        match self.get(b, row, name)? {
            Value::Zero => Some(0),
            Value::Uint(v) => Some(v),
            Value::Int(v) => Some(v as u64),
            _ => None,
        }
    }

    /// Where the data of `name` in `row` lies (from the table's first byte).
    pub fn data(&self, b: &[u8], row: usize, name: &str) -> Option<Range<usize>> {
        match self.get(b, row, name)? {
            Value::Data(r) => Some(r),
            _ => None,
        }
    }

    /// Writes `v` into the integer cell of `name` in `row` of the table bytes `b`, in place: refused
    /// (nothing written) for no such cell, a column of zero storage, a constant shared by more
    /// than one row, a string, data or float column, or a value too wide for the cell.
    pub fn set_uint(
        &self,
        b: &mut [u8],
        row: usize,
        name: &str,
        v: u64,
    ) -> Result<(), ArchiveError> {
        let refuse = |why: String| ArchiveError::format(WHAT, why);
        let c = self
            .column(name)
            .ok_or_else(|| refuse(format!("no column {name}")))?;
        if !c.ty.integer() {
            return Err(refuse(format!("{name} holds no integer")));
        }
        if c.storage == Storage::Constant && self.rows > 1 {
            return Err(refuse(format!("{name} is one value for every row")));
        }
        let r = self
            .cell(row, name)
            .ok_or_else(|| refuse(format!("{name} has no cell to write in row {row}")))?;
        let w = c.ty.width();
        if w < 8 && v >> (w * 8) != 0 {
            return Err(refuse(format!("{v} does not fit the {}-byte {name}", w)));
        }
        let cell = b
            .get_mut(r)
            .ok_or_else(|| refuse("the cell lies past the table".into()))?;
        cell.copy_from_slice(&v.to_be_bytes()[8 - w..]);
        Ok(())
    }
}

/// The table `b` with the data of `name` in `row` replaced by `new`, in place: the data cells
/// after it in the pool move by the growth rounded up to `align` (zeros fill the gap), its length
/// cell takes `new`'s length and the size field the new end; everything else stays byte for
/// byte, bytes past the table too. With `new` no longer than the old place nothing moves.
pub fn splice_data(
    b: &[u8],
    row: usize,
    name: &str,
    new: &[u8],
    align: usize,
) -> Result<Vec<u8>, ArchiveError> {
    let t = read(b)?;
    let bad = |why: &str| ArchiveError::format(WHAT, why.to_string());
    let c = t
        .column(name)
        .filter(|c| c.ty == Type::Data && c.storage != Storage::Zero)
        .ok_or_else(|| bad("no such data column"))?;
    if c.storage == Storage::Constant && t.rows > 1 {
        return Err(bad("a data constant shared by several rows"));
    }
    let cell = t.cell(row, name).ok_or_else(|| bad("no such row"))?;
    let v = be(b, cell.start, 8).ok_or_else(|| bad("a cell outside the table"))?;
    let (off, len) = ((v >> 32) as usize, (v & 0xFFFF_FFFF) as usize);
    // every data cell of the table: (where the cell is, its offset)
    let mut cells = Vec::new();
    for col in t.columns.iter().filter(|c| c.ty == Type::Data) {
        let places: Vec<usize> = match col.storage {
            Storage::Zero => Vec::new(),
            Storage::Constant => vec![col.at],
            Storage::PerRow => (0..t.rows as usize)
                .map(|r| t.rows_at + r * t.row_len + col.at)
                .collect(),
        };
        for at in places {
            let o = be(b, at, 4).ok_or_else(|| bad("a cell outside the table"))? as usize;
            cells.push((at, o));
        }
    }
    let pool = t.data.end - t.data.start;
    let next = cells
        .iter()
        .map(|&(_, o)| o)
        .filter(|&o| o > off)
        .min()
        .unwrap_or(pool)
        .max(off + len);
    let room = next - off;
    let grow = new
        .len()
        .saturating_sub(room)
        .next_multiple_of(align.max(1));
    let size = t.data.end + grow;
    if size - 8 > u32::MAX as usize || new.len() > u32::MAX as usize {
        return Err(bad("the table would be larger than 4 GiB"));
    }
    let start = t.data.start + off;
    let mut out = Vec::with_capacity(b.len() + grow);
    out.extend_from_slice(&b[..start]);
    out.extend_from_slice(new);
    out.resize(start + room + grow, 0);
    out.extend_from_slice(&b[t.data.start + next..]);
    if grow > 0 {
        for &(at, o) in &cells {
            if o > off {
                out[at..at + 4].copy_from_slice(&((o + grow) as u32).to_be_bytes());
            }
        }
        out[4..8].copy_from_slice(&((size - 8) as u32).to_be_bytes());
    }
    out[cell.start + 4..cell.start + 8].copy_from_slice(&(new.len() as u32).to_be_bytes());
    Ok(out)
}

/// A value to build a table with ([`build`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// An integer of any width (a signed one as its two's-complement bits).
    Int(u64),
    Float(f64),
    Str(String),
    Data(Vec<u8>),
}

/// A column to build a table with: per row as many values as rows, a constant one, zero none.
#[derive(Debug, Clone, PartialEq)]
pub struct Col {
    pub name: String,
    pub storage: Storage,
    pub ty: Type,
    pub values: Vec<Cell>,
}

impl Col {
    pub fn new(name: &str, storage: Storage, ty: Type, values: Vec<Cell>) -> Col {
        Col {
            name: name.to_string(),
            storage,
            ty,
            values,
        }
    }
}

/// A new table named `name` of `columns` and `rows` rows, laid out as the samples are: header,
/// columns, rows, strings (`<NULL>` first), data. For synthetic files and tests.
pub fn build(name: &str, columns: &[Col], rows: usize) -> Vec<u8> {
    let mut strings: Vec<u8> = b"<NULL>\0".to_vec();
    let mut data: Vec<u8> = Vec::new();
    let string = |s: &str, strings: &mut Vec<u8>| {
        let at = strings.len() as u64;
        strings.extend(s.as_bytes());
        strings.push(0);
        at
    };
    let name_at = string(name, &mut strings);
    let mut put = |c: &Cell, ty: Type, out: &mut Vec<u8>, strings: &mut Vec<u8>| {
        let v = match c {
            Cell::Int(v) => *v,
            Cell::Float(f) if ty == Type::F32 => u64::from((*f as f32).to_bits()),
            Cell::Float(f) => f.to_bits(),
            Cell::Str(s) => string(s, strings),
            Cell::Data(d) => {
                let at = data.len() as u64;
                data.extend(d);
                at << 32 | d.len() as u64
            }
        };
        out.extend(&v.to_be_bytes()[8 - ty.width()..]);
    };
    let mut defs = Vec::new();
    let mut row_len = 0;
    for c in columns {
        let storage = match c.storage {
            Storage::Zero => 0x10,
            Storage::Constant => 0x30,
            Storage::PerRow => 0x50,
        };
        defs.push(storage | c.ty.nibble());
        defs.extend((string(&c.name, &mut strings) as u32).to_be_bytes());
        match c.storage {
            Storage::Constant => put(&c.values[0], c.ty, &mut defs, &mut strings),
            Storage::PerRow => row_len += c.ty.width(),
            Storage::Zero => {}
        }
    }
    let mut table_rows = Vec::new();
    for r in 0..rows {
        for c in columns.iter().filter(|c| c.storage == Storage::PerRow) {
            put(&c.values[r], c.ty, &mut table_rows, &mut strings);
        }
    }
    let rows_at = COLUMNS + defs.len();
    let strings_at = rows_at + table_rows.len();
    let data_at = strings_at + strings.len();
    let size = data_at + data.len();
    let mut b = MAGIC.to_vec();
    b.extend(((size - 8) as u32).to_be_bytes());
    b.extend(1u16.to_be_bytes());
    b.extend(((rows_at - 8) as u16).to_be_bytes());
    b.extend(((strings_at - 8) as u32).to_be_bytes());
    b.extend(((data_at - 8) as u32).to_be_bytes());
    b.extend((name_at as u32).to_be_bytes());
    b.extend((columns.len() as u16).to_be_bytes());
    b.extend((row_len as u16).to_be_bytes());
    b.extend((rows as u32).to_be_bytes());
    b.extend(defs);
    b.extend(table_rows);
    b.extend(strings);
    b.extend(data);
    b
}

#[cfg(test)]
mod tests {
    #[test]
    fn splice_data_moves_what_follows() {
        let cols = [
            Col::new(
                "Id",
                Storage::PerRow,
                Type::U16,
                vec![Cell::Int(7), Cell::Int(8)],
            ),
            Col::new(
                "Blob",
                Storage::PerRow,
                Type::Data,
                vec![
                    Cell::Data(b"first".to_vec()),
                    Cell::Data(b"second".to_vec()),
                ],
            ),
            Col::new(
                "Tail",
                Storage::Constant,
                Type::Data,
                vec![Cell::Data(b"tail".to_vec())],
            ),
        ];
        let mut b = build("T", &cols, 2);
        b.extend_from_slice(b"after");
        let t = read(&b).unwrap();
        let data = |b: &[u8], t: &Table, row, name| b[t.data(b, row, name).unwrap()].to_vec();
        // the same bytes: nothing changes
        assert_eq!(splice_data(&b, 0, "Blob", b"first", 32).unwrap(), b);
        // shorter: in place, the length follows
        let out = splice_data(&b, 0, "Blob", b"fir", 32).unwrap();
        assert_eq!(out.len(), b.len());
        let t2 = read(&out).unwrap();
        assert_eq!(data(&out, &t2, 0, "Blob"), b"fir");
        assert_eq!(data(&out, &t2, 1, "Blob"), b"second");
        // longer: what follows moves by a multiple of 32, bytes past the table stay
        let long = vec![5u8; 70];
        let out = splice_data(&b, 0, "Blob", &long, 32).unwrap();
        assert_eq!((out.len() - b.len()) % 32, 0);
        let t3 = read(&out).unwrap();
        assert_eq!(data(&out, &t3, 0, "Blob"), long);
        assert_eq!(data(&out, &t3, 1, "Blob"), b"second");
        assert_eq!(data(&out, &t3, 0, "Tail"), b"tail");
        assert_eq!(t3.uint(&out, 1, "Id"), Some(8));
        assert!(out.ends_with(b"after"));
        assert_eq!(read(&out).unwrap().len(), t.len() + out.len() - b.len());
        assert!(splice_data(&b, 0, "Id", b"x", 32).is_err());
    }

    use super::*;

    const TYPES: [Type; 12] = [
        Type::U8,
        Type::S8,
        Type::U16,
        Type::S16,
        Type::U32,
        Type::S32,
        Type::U64,
        Type::S64,
        Type::F32,
        Type::F64,
        Type::Str,
        Type::Data,
    ];

    fn cell(ty: Type, row: usize) -> Cell {
        let r = row as u64;
        match ty {
            Type::F32 | Type::F64 => Cell::Float(1.5 + r as f64),
            Type::Str => Cell::Str(format!("value {r}")),
            Type::Data => Cell::Data(vec![0xA0 | r as u8; 3 + row]),
            Type::S8 | Type::S16 | Type::S32 | Type::S64 => Cell::Int((-2 - r as i64) as u64),
            _ => Cell::Int(0x70 + r),
        }
    }

    fn want(ty: Type, row: usize) -> Value {
        let r = row as u64;
        match ty {
            Type::F32 | Type::F64 => Value::Float(1.5 + r as f64),
            Type::Str => Value::Str(format!("value {r}")),
            Type::Data => unreachable!("data is checked by its range"),
            Type::S8 | Type::S16 | Type::S32 | Type::S64 => Value::Int(-2 - r as i64),
            _ => Value::Uint(0x70 + r),
        }
    }

    /// A table of every type in every storage, two rows.
    fn every() -> (Vec<u8>, Vec<Col>) {
        let mut cols = Vec::new();
        for ty in TYPES {
            cols.push(Col::new(&format!("z{ty:?}"), Storage::Zero, ty, vec![]));
            cols.push(Col::new(
                &format!("c{ty:?}"),
                Storage::Constant,
                ty,
                vec![cell(ty, 0)],
            ));
            cols.push(Col::new(
                &format!("r{ty:?}"),
                Storage::PerRow,
                ty,
                vec![cell(ty, 0), cell(ty, 1)],
            ));
        }
        (build("Every", &cols, 2), cols)
    }

    #[test]
    fn utf_table_columns_all_storages_and_types() {
        let (b, _) = every();
        let t = read(&b).unwrap();
        assert_eq!(t.name, "Every");
        assert_eq!(t.rows, 2);
        assert_eq!(t.len(), b.len());
        assert_eq!(t.columns.len(), 36);
        for ty in TYPES {
            let z = t.column(&format!("z{ty:?}")).unwrap();
            assert_eq!((z.storage, z.ty), (Storage::Zero, ty));
            for row in 0..2 {
                assert_eq!(t.get(&b, row, &format!("z{ty:?}")), Some(Value::Zero));
                let c = t.get(&b, row, &format!("c{ty:?}")).unwrap();
                let r = t.get(&b, row, &format!("r{ty:?}")).unwrap();
                match ty {
                    Type::Data => {
                        let range = t.data(&b, row, &format!("r{ty:?}")).unwrap();
                        assert_eq!(b[range], vec![0xA0 | row as u8; 3 + row]);
                        let range = t.data(&b, row, &format!("c{ty:?}")).unwrap();
                        assert_eq!(b[range], vec![0xA0; 3]);
                        assert!(matches!(c, Value::Data(_)));
                    }
                    _ => {
                        assert_eq!(c, want(ty, 0), "{ty:?} constant");
                        assert_eq!(r, want(ty, row), "{ty:?} row {row}");
                    }
                }
            }
        }
        assert_eq!(t.uint(&b, 1, "rU16"), Some(0x71));
        assert_eq!(t.uint(&b, 1, "zU64"), Some(0), "zero storage reads 0");
        assert_eq!(t.uint(&b, 0, "nothing"), None);
        assert_eq!(t.get(&b, 2, "rU8"), None, "no third row");
        // in place: only the cell changes, the table keeps its layout
        let mut w = b.clone();
        t.set_uint(&mut w, 1, "rU32", 0xDEAD_BEEF).unwrap();
        let cellr = t.cell(1, "rU32").unwrap();
        assert_eq!(w[cellr.clone()], 0xDEAD_BEEFu32.to_be_bytes());
        assert_eq!(w[..cellr.start], b[..cellr.start]);
        assert_eq!(w[cellr.end..], b[cellr.end..]);
        assert_eq!(read(&w).unwrap().uint(&w, 1, "rU32"), Some(0xDEAD_BEEF));
        // a value too wide for its cell, a zero cell, a constant over two rows, a string: refused
        let mut w = b.clone();
        assert!(t.set_uint(&mut w, 0, "rU16", 0x1_0000).is_err());
        assert!(t.set_uint(&mut w, 0, "zU32", 1).is_err());
        assert!(t.set_uint(&mut w, 0, "cU32", 1).is_err());
        assert!(t.set_uint(&mut w, 0, "rStr", 1).is_err());
        assert_eq!(w, b, "nothing written by a refusal");
        assert!(t.set_uint(&mut w, 0, "rU16", 0xFFFF).is_ok());
        // a one-row table's constant cell may be written
        let one = build(
            "One",
            &[Col::new(
                "k",
                Storage::Constant,
                Type::U64,
                vec![Cell::Int(5)],
            )],
            1,
        );
        let t = read(&one).unwrap();
        let mut w = one.clone();
        t.set_uint(&mut w, 0, "k", 9).unwrap();
        assert_eq!(read(&w).unwrap().uint(&w, 0, "k"), Some(9));
    }

    #[test]
    fn utf_hostile_offsets() {
        let (b, _) = every();
        let be32 =
            |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        let be16 =
            |b: &mut Vec<u8>, at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let t = read(&b).unwrap();
        // the size past the buffer, the rows past the strings, strings past the data, data past
        // the end, a column count and row count beyond the table
        type Case<'a> = Box<dyn Fn(&mut Vec<u8>) + 'a>;
        let cases: Vec<Case> = vec![
            Box::new(|b| be32(b, 4, u32::MAX)),
            Box::new(|b| be32(b, 4, 0x10)),
            Box::new(|b| be16(b, 10, 0xFFF0)),
            Box::new(|b| be32(b, 12, 0xFFFF_FFF0)),
            Box::new(|b| be32(b, 16, 0xFFFF_FFF0)),
            Box::new(|b| be16(b, 24, 0xFFFF)),
            Box::new(|b| be32(b, 28, u32::MAX)),
            Box::new(|b| be16(b, 26, 0xFFFF)),
            Box::new(|b| be32(b, 20, 0xFFFF_0000)),
            Box::new(|b| b[0] = b'#'),
            Box::new(|b| b[0x20] = 0x5C),
        ];
        for (i, c) in cases.iter().enumerate() {
            let mut bad = b.clone();
            c(&mut bad);
            assert!(read(&bad).is_err(), "case {i}");
        }
        // a string cell pointing outside the pool, a data cell outside the data: no value
        let mut bad = b.clone();
        let at = t.cell(0, "rStr").unwrap().start;
        be32(&mut bad, at, 0xFFFF_0000);
        assert_eq!(t.get(&bad, 0, "rStr"), None);
        let mut bad = b.clone();
        let at = t.cell(0, "rData").unwrap().start;
        be32(&mut bad, at + 4, 0xFFFF_0000);
        assert_eq!(t.data(&bad, 0, "rData"), None);
        assert_eq!(t.get(&bad, 0, "rData"), None);
        // every prefix of a table is refused, none panics
        for n in 0..b.len() {
            assert!(read(&b[..n]).is_err(), "prefix {n}");
        }
        // an XOR-encrypted table is told and refused with that reason
        let enc = xor(&b);
        assert!(is_encrypted(&enc));
        assert!(!is_encrypted(&b));
        let err = read(&enc).unwrap_err().to_string();
        assert!(err.contains("encrypted"), "{err}");
        assert_eq!(xor(&enc), b, "the keystream is its own inverse");
    }

    #[test]
    fn utf_looks_from_its_head() {
        let (b, _) = every();
        assert!(looks_utf(&b));
        assert!(looks_utf(&b[..0x20]));
        assert!(!looks_utf(&b[..0x10]));
        let mut bad = b.clone();
        bad[4..8].copy_from_slice(&3u32.to_be_bytes());
        assert!(!looks_utf(&bad));
        assert!(!looks_utf(b"CGFX and more bytes after that ......"));
    }
}
