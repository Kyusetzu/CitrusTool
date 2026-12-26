//! Tables of Mario Kart 7, shown and changed as CSV: a cell whose text did not change keeps its
//! bytes; rows, columns and the names of both stay. All numbers are little-endian.
//!
//! - Parameter tables (kart points, item odds, computer drivers): what a cell is (u32: 0 a whole
//!   number, 1 a float, 2 three floats), the numbers of rows and columns (u32), the row names, the
//!   column names (32 bytes each, zero-filled), the smallest and the largest value of each column
//!   (two floats), and the cells row by row. The file ends with its last cell, so its length tells
//!   it from any other file. The smallest and largest values are left as they are: the games' own
//!   tables hold cells outside them.
//! - The object list (`FBOC`): 160 bytes per object of a course, among them its files' name, what
//!   shape it is hit as and how large that is.
//! - Hit tables: what happens when an object is hit, a column per case, and which row each object
//!   has.
//! - The places of a course's two map pictures (33 bytes, no magic).

use crate::TextError;

const WHAT: &str = "table";
const HEAD: usize = 12;
const NAME: usize = 32;
/// More rows, columns or cells than this are no table (the samples have 220 rows or 108 columns at
/// most, and 3,520 cells): it shows as text, which has to stay readable.
const MAX: usize = 1024;
const MAX_CELLS: usize = 1 << 16;
/// The object list: its header and a row.
const OBJECTS: (usize, usize) = (8, 160);
/// The columns of the object list: name, place in a row, cell. What the numbered ones do is not
/// known.
const OBJECT: [(&str, usize, Cell); 12] = [
    ("name", 0x20, Cell::Name(64)),
    ("particles", 0x60, Cell::Name(64)),
    ("flags", 2, Cell::Short),
    ("value 4", 4, Cell::Short),
    ("value 6", 6, Cell::Short),
    ("distance 1", 8, Cell::Word),
    ("distance 2", 0xC, Cell::Word),
    ("distance 3", 0x10, Cell::Word),
    ("hit shape", 0x15, Cell::Byte),
    ("hit size 1", 0x16, Cell::Short),
    ("hit size 2", 0x18, Cell::Short),
    ("hit size 3", 0x1A, Cell::Short),
];
/// The fewest rows and the most columns of a hit table (the samples: 220 rows, 4 or 16 columns).
const HITS: (usize, usize) = (8, 64);
/// A hit table is not larger than this: a file has to be read whole to tell it is one.
const HITS_MAX: u64 = 1 << 16;
/// The file of the map pictures' places: two rectangles and a byte.
const MAPS: usize = 33;
const MAPS_END: u8 = 10;
const EDGES: [&str; 4] = ["left", "bottom", "right", "top"];

fn bad(why: impl Into<String>) -> TextError {
    TextError::format(WHAT, why)
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn short(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?).into())
}

/// What a table's cells are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    Whole,
    Float,
    Floats,
    Byte,
    Short,
    Word,
    /// A name in this many bytes, zero-filled.
    Name(usize),
}

impl Cell {
    fn size(self) -> usize {
        match self {
            Cell::Whole | Cell::Float | Cell::Word => 4,
            Cell::Floats => 12,
            Cell::Byte => 1,
            Cell::Short => 2,
            Cell::Name(n) => n,
        }
    }

    /// The cell at `at`, as text; the caller has checked the table's length.
    fn text(self, b: &[u8], at: usize) -> String {
        let float = |i: usize| f32::from_bits(word(b, at + 4 * i).unwrap_or(0)).to_string();
        match self {
            Cell::Whole => (word(b, at).unwrap_or(0) as i32).to_string(),
            Cell::Float => float(0),
            Cell::Floats => format!("{} {} {}", float(0), float(1), float(2)),
            Cell::Byte => b.get(at).copied().unwrap_or(0).to_string(),
            Cell::Short => short(b, at).unwrap_or(0).to_string(),
            Cell::Word => word(b, at).unwrap_or(0).to_string(),
            Cell::Name(n) => {
                let field = b.get(at..at + n).unwrap_or_default();
                let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
                let text = String::from_utf8_lossy(&field[..end]);
                text.replace(char::is_control, "\u{FFFD}")
                    .trim()
                    .to_string()
            }
        }
    }

    /// The bytes of a cell written as `text`.
    fn bytes(self, text: &str) -> Option<Vec<u8>> {
        let float = |t: &str| t.parse::<f32>().ok().filter(|v| v.is_finite());
        match self {
            Cell::Whole => text.parse::<i32>().ok().map(|v| v.to_le_bytes().to_vec()),
            Cell::Float => float(text).map(|v| v.to_le_bytes().to_vec()),
            Cell::Floats => {
                let all: Option<Vec<f32>> = text.split_whitespace().map(float).collect();
                let all = all.filter(|v| v.len() == 3)?;
                Some(all.iter().flat_map(|v| v.to_le_bytes()).collect())
            }
            Cell::Byte => text.parse::<u8>().ok().map(|v| vec![v]),
            Cell::Short => text.parse::<u16>().ok().map(|v| v.to_le_bytes().to_vec()),
            Cell::Word => text.parse::<u32>().ok().map(|v| v.to_le_bytes().to_vec()),
            Cell::Name(n) => {
                let clean = text.bytes().all(|c| (0x20..0x7F).contains(&c));
                let mut out = text.as_bytes().to_vec();
                (clean && out.len() < n).then(|| {
                    out.resize(n, 0);
                    out
                })
            }
        }
    }

    /// What a cell takes, for a message.
    fn wants(self) -> String {
        match self {
            Cell::Whole => "a whole number".into(),
            Cell::Float => "a number (with a point, like 1.5)".into(),
            Cell::Floats => "three numbers with spaces between".into(),
            Cell::Byte => "a whole number from 0 to 255".into(),
            Cell::Short => "a whole number from 0 to 65535".into(),
            Cell::Word => "a whole number from 0 on".into(),
            Cell::Name(n) => format!("a name of plain letters, {} at most", n - 1),
        }
    }
}

/// Which table a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Parameters(Cell),
    Objects,
    Hits,
    Maps,
}

/// Where a table's parts lie.
#[derive(Debug, Clone, Copy)]
struct Shape {
    kind: Kind,
    rows: usize,
    columns: usize,
}

impl Shape {
    /// The table a file of `len` bytes that starts with `head` is, by its header, its length and
    /// what `head` shows of its names.
    fn of(head: &[u8], len: u64) -> Option<Shape> {
        Shape::objects(head, len)
            .or_else(|| Shape::maps(head, len))
            .or_else(|| Shape::parameters(head, len))
            .or_else(|| Shape::hits(head, len))
    }

    fn parameters(head: &[u8], len: u64) -> Option<Shape> {
        let cell = match word(head, 0)? {
            0 => Cell::Whole,
            1 => Cell::Float,
            2 => Cell::Floats,
            _ => return None,
        };
        let (rows, columns) = (word(head, 4)? as usize, word(head, 8)? as usize);
        if !(1..=MAX).contains(&rows) || !(1..=MAX).contains(&columns) || rows * columns > MAX_CELLS
        {
            return None;
        }
        let shape = Shape {
            kind: Kind::Parameters(cell),
            rows,
            columns,
        };
        if shape.at(rows, 0) as u64 != len {
            return None;
        }
        let names = &head[HEAD..head.len().min(HEAD + NAME * (rows + columns))];
        let sound = names.chunks_exact(NAME).all(|f| name(f).is_some());
        (sound && names.len() >= NAME).then_some(shape)
    }

    fn objects(head: &[u8], len: u64) -> Option<Shape> {
        let (start, row) = OBJECTS;
        let rows = short(head, 6)?;
        (head.starts_with(b"FBOC")
            && short(head, 4) == Some(start)
            && (1..=MAX).contains(&rows)
            && (start + row * rows) as u64 == len)
            .then_some(Shape {
                kind: Kind::Objects,
                rows,
                columns: OBJECT.len(),
            })
    }

    /// The rows and columns a hit table's header would state, and how many objects it would know.
    fn hits_stated(head: &[u8], len: u64) -> Option<(usize, usize, usize)> {
        let (rows, columns) = (short(head, 0)?, short(head, 2)?);
        if !(HITS.0..=MAX).contains(&rows) || !(1..=HITS.1).contains(&columns) || len > HITS_MAX {
            return None;
        }
        let rest = usize::try_from(len)
            .ok()?
            .checked_sub(4 + rows * (2 + 2 * columns))?;
        (rest % 2 == 0 && rest / 2 >= rows).then_some((rows, columns, rest / 2))
    }

    /// Only the whole file tells: the row of each object, listed at the end, has to be the row that
    /// names it.
    fn hits(head: &[u8], len: u64) -> Option<Shape> {
        let (rows, columns, objects) = Shape::hits_stated(head, len)?;
        if head.len() as u64 != len {
            return None;
        }
        let shape = Shape {
            kind: Kind::Hits,
            rows,
            columns,
        };
        let list = 4 + rows * (2 + 2 * columns);
        let mut named = 0;
        for object in 0..objects {
            match short(head, list + 2 * object)? {
                0xFFFF => {}
                row if row < rows && short(head, shape.row(row)) == Some(object) => named += 1,
                _ => return None,
            }
        }
        (named == rows).then_some(shape)
    }

    fn maps(head: &[u8], len: u64) -> Option<Shape> {
        if len != MAPS as u64 || head.get(MAPS - 1) != Some(&MAPS_END) {
            return None;
        }
        let edge = |i: usize| word(head, 4 * i).map(f32::from_bits);
        let sound = |at: usize| {
            let v = [edge(at)?, edge(at + 1)?, edge(at + 2)?, edge(at + 3)?];
            let sane = v.iter().all(|v| v.is_finite() && v.abs() < 1e6);
            // the depth of a course grows towards the lower edge
            (sane && v[2] - v[0] >= 1.0 && v[1] - v[3] >= 1.0).then_some(())
        };
        sound(0)?;
        sound(4)?;
        Some(Shape {
            kind: Kind::Maps,
            rows: 2,
            columns: EDGES.len(),
        })
    }

    /// Where `row` starts.
    fn row(self, row: usize) -> usize {
        match self.kind {
            Kind::Parameters(cell) => {
                HEAD + NAME * (self.rows + self.columns)
                    + 8 * self.columns
                    + row * self.columns * cell.size()
            }
            Kind::Objects => OBJECTS.0 + OBJECTS.1 * row,
            Kind::Hits => 4 + row * (2 + 2 * self.columns),
            Kind::Maps => 16 * row,
        }
    }

    fn cell(self, column: usize) -> Cell {
        match self.kind {
            Kind::Parameters(cell) => cell,
            Kind::Objects => OBJECT[column].2,
            Kind::Hits => Cell::Short,
            Kind::Maps => Cell::Float,
        }
    }

    /// Where the cell of `row` and `column` starts.
    fn at(self, row: usize, column: usize) -> usize {
        self.row(row)
            + match self.kind {
                Kind::Parameters(cell) => column * cell.size(),
                Kind::Objects => OBJECT[column].1,
                Kind::Hits => 2 + 2 * column,
                Kind::Maps => 4 * column,
            }
    }

    /// The first line's first cell: what the row names are.
    fn corner(self) -> &'static str {
        match self.kind {
            Kind::Parameters(_) => "row",
            Kind::Objects | Kind::Hits => "object",
            Kind::Maps => "map",
        }
    }

    fn row_name(self, b: &[u8], row: usize) -> Option<String> {
        match self.kind {
            Kind::Parameters(_) => {
                let at = HEAD + NAME * row;
                name(b.get(at..at + NAME)?).map(str::to_string)
            }
            Kind::Objects | Kind::Hits => short(b, self.row(row)).map(|id| id.to_string()),
            Kind::Maps => Some((row + 1).to_string()),
        }
    }

    fn column_name(self, b: &[u8], column: usize) -> Option<String> {
        match self.kind {
            Kind::Parameters(_) => {
                let at = HEAD + NAME * (self.rows + column);
                name(b.get(at..at + NAME)?).map(str::to_string)
            }
            Kind::Objects => Some(OBJECT[column].0.to_string()),
            Kind::Hits => Some(format!("case {}", column + 1)),
            Kind::Maps => Some(EDGES[column].to_string()),
        }
    }
}

/// The name that fills a 32-byte field, None when it holds anything but a name and zeros.
fn name(field: &[u8]) -> Option<&str> {
    let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
    let clean = field[..end].iter().all(|c| (0x20..0x7F).contains(c));
    let zeros = field[end..].iter().all(|&c| c == 0);
    (end > 0 && clean && zeros).then(|| std::str::from_utf8(&field[..end]).ok())?
}

/// Whether a file of `len` bytes that starts as `head` is a table.
pub fn is_table(head: &[u8], len: u64) -> bool {
    Shape::of(head, len).is_some()
}

/// Whether only the whole file tells if it is a table, and `head` is not all of it.
pub fn needs_all(head: &[u8], len: u64) -> bool {
    (head.len() as u64) < len && Shape::hits_stated(head, len).is_some()
}

/// The numbers of rows and columns of a table ([`is_table`]).
pub fn size(head: &[u8], len: u64) -> Option<(usize, usize)> {
    Shape::of(head, len).map(|s| (s.rows, s.columns))
}

/// The texts of the header line and of every row, the row's name first.
fn grid(b: &[u8]) -> Result<(Shape, Vec<Vec<String>>), TextError> {
    let shape = Shape::of(b, b.len() as u64).ok_or_else(|| bad("no table"))?;
    let unnamed = || bad("a name is no text");
    let mut lines = vec![vec![shape.corner().to_string()]];
    for column in 0..shape.columns {
        lines[0].push(shape.column_name(b, column).ok_or_else(unnamed)?);
    }
    for row in 0..shape.rows {
        let mut line = vec![shape.row_name(b, row).ok_or_else(unnamed)?];
        for column in 0..shape.columns {
            line.push(shape.cell(column).text(b, shape.at(row, column)));
        }
        lines.push(line);
    }
    Ok((shape, lines))
}

/// The table `b` as CSV: the column names, then a line per row, its name first. Three floats are
/// one cell, spaces between.
pub fn to_csv(b: &[u8]) -> Result<String, TextError> {
    let quoted = |cell: &String| {
        if cell.contains([',', ';', '"', '\t']) {
            format!("\"{}\"", cell.replace('"', "\"\""))
        } else {
            cell.clone()
        }
    };
    let mut out = String::new();
    for line in grid(b)?.1 {
        out.push_str(&line.iter().map(quoted).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    Ok(out)
}

/// The cells of one line of CSV; spaces around a cell do not count.
pub(crate) fn cells(line: &str, comma: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let last = out.last_mut().expect("one cell at least");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                last.push('"');
            }
            '"' if quoted || last.trim().is_empty() => quoted = !quoted,
            c if c == comma && !quoted => out.push(String::new()),
            c => last.push(c),
        }
    }
    out.iter().map(|c| c.trim().to_string()).collect()
}

/// The table `b` with the cells of `csv` ([`to_csv`], with commas, semicolons or tabs between, as
/// spreadsheets write it). Its rows, columns and names must be the table's.
pub fn from_csv(b: &[u8], csv: &str) -> Result<Vec<u8>, TextError> {
    let (shape, old) = grid(b)?;
    let csv = csv.trim_start_matches('\u{FEFF}');
    let first = csv.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    // the separator by which the first line names the table's columns, else the likeliest
    let comma = [',', ';', '\t']
        .into_iter()
        .max_by_key(|&c| {
            let line = cells(first, c);
            let named = line
                .iter()
                .skip(1)
                .eq(old[0].iter().skip(1).map(|n| n.trim()));
            (named, line.len(), c == ',')
        })
        .unwrap_or(',');
    let new: Vec<Vec<String>> = (csv.lines())
        .filter(|l| !l.trim().is_empty())
        .map(|l| cells(l, comma))
        .collect();
    if new.len() != old.len() {
        return Err(bad(format!(
            "the text has {} rows, the table {}: rows cannot be added or taken away",
            new.len().saturating_sub(1),
            shape.rows
        )));
    }
    let names = &old[0];
    let mut out = b.to_vec();
    for (i, (new, old)) in new.iter().zip(&old).enumerate() {
        let row = &old[0];
        if new.len() != old.len() {
            return Err(bad(format!(
                "line {} ({row}) has {} cells, not {}",
                i + 1,
                new.len(),
                old.len()
            )));
        }
        let fixed = if i == 0 { old.len() } else { 1 };
        // the corner is no name of the table
        let from = usize::from(i == 0);
        if let Some(k) = (from..fixed).find(|&k| new[k] != old[k].trim()) {
            return Err(bad(format!(
                "line {}: “{}” stands where the table has “{}”; names and their order stay",
                i + 1,
                new[k],
                old[k]
            )));
        }
        for k in fixed..old.len() {
            if new[k] == old[k] {
                continue;
            }
            let cell = shape.cell(k - 1);
            let bytes = cell.bytes(&new[k]).ok_or_else(|| {
                let (column, want) = (&names[k], cell.wants());
                bad(format!("{row}, {column}: “{}” is not {want}", new[k]))
            })?;
            let at = shape.at(i - 1, k - 1);
            out[at..at + bytes.len()].copy_from_slice(&bytes);
        }
    }
    if Shape::of(&out, out.len() as u64).is_none() {
        let edges =
            "each map needs its left edge left of its right one, and its bottom above its top";
        return Err(bad(match shape.kind {
            Kind::Maps => edges,
            _ => "the game would not take these values as a table",
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{hits_bytes, objects_bytes, table_bytes};

    fn floats() -> Vec<u8> {
        let v = |x: f32| x.to_le_bytes().to_vec();
        table_bytes(
            1,
            &["Mario", "Toad, small"],
            &["Speed", "Weight"],
            &[v(1.5), v(-0.0), v(0.1), v(f32::NAN)],
        )
    }

    #[test]
    fn a_table_shows_as_csv_and_goes_back_byte_for_byte() {
        let b = floats();
        let csv = to_csv(&b).unwrap();
        assert_eq!(
            csv,
            "row,Speed,Weight\nMario,1.5,-0\n\"Toad, small\",0.1,NaN\n"
        );
        assert_eq!(from_csv(&b, &csv).unwrap(), b);
        // as a spreadsheet writes it
        let sheet = "\u{FEFF}row;Speed;Weight\r\nMario;1.5;-0\r\n\"Toad, small\";0.1;NaN\r\n";
        assert_eq!(from_csv(&b, sheet).unwrap(), b);
        assert_eq!(size(&b, b.len() as u64), Some((2, 2)));
    }

    #[test]
    fn a_changed_cell_changes_its_own_bytes_alone() {
        let b = floats();
        let csv = to_csv(&b).unwrap().replace("0.1", "2.25");
        let new = from_csv(&b, &csv).unwrap();
        assert_eq!(to_csv(&new).unwrap(), csv);
        let differ: Vec<usize> = (0..b.len()).filter(|&i| b[i] != new[i]).collect();
        let at = b.len() - 8;
        assert!(
            differ.iter().all(|i| (at..at + 4).contains(i)),
            "{differ:?}"
        );

        let whole = table_bytes(
            0,
            &["a"],
            &["x", "y"],
            &[7i32.to_le_bytes().to_vec(), (-3i32).to_le_bytes().to_vec()],
        );
        assert_eq!(to_csv(&whole).unwrap(), "row,x,y\na,7,-3\n");
        let new = from_csv(&whole, "row,x,y\na,7,40\n").unwrap();
        assert_eq!(to_csv(&new).unwrap(), "row,x,y\na,7,40\n");

        let three: Vec<u8> = [1.0f32, 2.0, 3.5]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let b = table_bytes(2, &["a"], &["pos"], &[three]);
        assert_eq!(to_csv(&b).unwrap(), "row,pos\na,1 2 3.5\n");
        let new = from_csv(&b, "row,pos\na,1 2 4\n").unwrap();
        assert_eq!(to_csv(&new).unwrap(), "row,pos\na,1 2 4\n");
    }

    #[test]
    fn the_separator_is_the_one_that_names_the_columns() {
        let cell = |v: i32| v.to_le_bytes().to_vec();
        let b = table_bytes(0, &["a"], &["x;y;z"], &[cell(1)]);
        assert_eq!(from_csv(&b, &to_csv(&b).unwrap()).unwrap(), b);
        let b = table_bytes(0, &["a"], &["p,q", "r"], &[cell(1), cell(2)]);
        assert_eq!(from_csv(&b, &to_csv(&b).unwrap()).unwrap(), b);
        assert_eq!(from_csv(&b, "\nrow;p,q;r\na;1;2\n").unwrap(), b);
    }

    #[test]
    fn what_the_table_cannot_hold_is_refused() {
        let b = floats();
        let csv = to_csv(&b).unwrap();
        let why = |text: String| from_csv(&b, &text).unwrap_err().to_string();
        assert!(why(csv.replace("1.5", "fast")).contains("Mario, Speed"));
        assert!(why(csv.replace("1.5", "inf")).contains("is not a number"));
        assert!(why(csv.replace("Mario", "Luigi")).contains("names and their order stay"));
        assert!(why(csv.replace("Weight", "Speed")).contains("names and their order stay"));
        assert!(why(format!("{csv}New,1,2\n")).contains("3 rows, the table 2"));
        assert!(why(csv.replace("1.5,", "")).contains("has 2 cells, not 3"));
        let whole = table_bytes(0, &["a"], &["x"], &[7i32.to_le_bytes().to_vec()]);
        assert!(from_csv(&whole, "row,x\na,7.5\n").is_err());
    }

    #[test]
    fn only_a_table_is_one() {
        let b = floats();
        let len = b.len() as u64;
        assert!(is_table(&b[..0x40], len));
        assert!(!is_table(&b, len + 1));
        assert!(!is_table(&b[..HEAD], len), "a name has to show");
        for (at, v) in [(0, 3), (4, 0), (8, 9), (HEAD, 0), (HEAD + 8, b'x')] {
            let mut c = b.clone();
            c[at] = v;
            assert!(!is_table(&c, len), "{at}");
        }
        assert!(!is_table(&[0; 64], 64));
        // too large to be shown as text
        let mut huge = b[..0x40].to_vec();
        huge[4..12].copy_from_slice(&[0, 4, 0, 0, 0, 4, 0, 0]);
        let len = HEAD + NAME * 2048 + 8 * 1024 + 4 * 1024 * 1024;
        assert!(!is_table(&huge, len as u64));
    }

    #[test]
    fn the_object_list_shows_and_changes_in_place() {
        let b = objects_bytes(&[(101, "CmnTree4", ""), (102, "Coin;Coin_s", "ef_dust")]);
        assert_eq!(size(&b[..0x40], b.len() as u64), Some((2, 12)));
        let csv = to_csv(&b).unwrap();
        assert!(
            csv.starts_with("object,name,particles,flags,value 4,"),
            "{csv}"
        );
        assert!(csv.contains("\n101,CmnTree4,,1024,1024,1500,6000,2000,4000,2,20,40,0\n"));
        assert!(csv.contains("\n102,\"Coin;Coin_s\",ef_dust,"));
        assert_eq!(from_csv(&b, &csv).unwrap(), b);
        let changed = csv
            .replace("CmnTree4,,", "Pot,ef_a,")
            .replace(",20,40,0", ",20,99,0");
        let new = from_csv(&b, &changed).unwrap();
        assert_eq!(to_csv(&new).unwrap(), changed);
        assert_eq!(from_csv(&new, &csv).unwrap(), b);
        let why = |text: String| from_csv(&b, &text).unwrap_err().to_string();
        assert!(why(csv.replace("CmnTree4", &"x".repeat(64))).contains("63 at most"));
        assert!(why(csv.replace("6000", "-1")).contains("101, distance 1"));
        assert!(why(csv.replace("\n101", "\n103")).contains("names and their order stay"));
        assert!(!is_table(&b[..b.len() - 1], b.len() as u64 - 1));
    }

    #[test]
    fn a_hit_table_is_told_by_the_rows_it_lists() {
        let ids = [2, 3, 5, 9, 4, 20, 21, 30];
        let b = hits_bytes(&ids, 4);
        let len = b.len() as u64;
        assert_eq!(size(&b, len), Some((8, 4)));
        assert!(needs_all(&b[..0x20], len) && !is_table(&b[..0x20], len));
        assert!(!needs_all(&b, len));
        let csv = to_csv(&b).unwrap();
        assert!(
            csv.starts_with("object,case 1,case 2,case 3,case 4\n2,0,1,2,3\n3,"),
            "{csv}"
        );
        assert_eq!(from_csv(&b, &csv).unwrap(), b);
        let new = from_csv(&b, &csv.replace("\n2,0,1", "\n2,7,1")).unwrap();
        assert_eq!(new[6..8], [7, 0]);
        // another row for an object, or none
        let list = b.len() - 2 * 31;
        for (at, v) in [(list + 2 * 2, 1), (list + 2 * 2, 0xFF), (list, 0), (4, 6)] {
            let mut c = b.clone();
            c[at] = v;
            assert!(!is_table(&c, len), "{at}: {v}");
        }
    }

    #[test]
    fn the_places_of_the_map_pictures_show() {
        let edges = [
            -1155.0f32, 1407.5, 1155.0, -1407.5, -100.0, 90.0, 100.0, -90.0,
        ];
        let mut b: Vec<u8> = edges.iter().flat_map(|v| v.to_le_bytes()).collect();
        b.push(10);
        let csv = to_csv(&b).unwrap();
        assert_eq!(
            csv,
            "map,left,bottom,right,top\n1,-1155,1407.5,1155,-1407.5\n2,-100,90,100,-90\n"
        );
        assert_eq!(from_csv(&b, &csv).unwrap(), b);
        // a picture turned inside out would no longer be told as one
        let why = from_csv(&b, &csv.replace(",100,", ",-200,")).unwrap_err();
        assert!(why.to_string().contains("left edge"), "{why}");
        // any 33 bytes are none
        assert!(!is_table(&[10; 33], 33));
        b[32] = 9;
        assert!(!is_table(&b, 33));
    }
}
