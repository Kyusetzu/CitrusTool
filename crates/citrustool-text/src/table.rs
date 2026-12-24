//! Parameter tables (Mario Kart 7: kart points, item odds, computer drivers), shown and changed as
//! CSV.
//!
//! What a cell is (u32: 0 a whole number, 1 a float, 2 three floats), the numbers of rows and
//! columns (u32), the row names, the column names (32 bytes each, zero-filled), the smallest and
//! the largest value of each column (two floats), and the cells row by row. All little-endian. The
//! file ends with its last cell, so its length tells it from any other file.
//!
//! The smallest and largest values are left as they are: the games' own tables hold cells outside
//! them. Rows, columns and names stay too; a cell whose text did not change keeps its bytes.

use crate::TextError;

const WHAT: &str = "table";
const HEAD: usize = 12;
const NAME: usize = 32;
/// More rows, columns or cells than this are no table (the samples have 108 rows or columns at
/// most, and 2,352 cells): it shows as text, which has to stay readable.
const MAX: usize = 1024;
const MAX_CELLS: usize = 1 << 16;
/// The first line's first cell: the corner above the row names.
const CORNER: &str = "row";

fn bad(why: impl Into<String>) -> TextError {
    TextError::format(WHAT, why)
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What a table's cells are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    Whole,
    Float,
    Floats,
}

/// Where a table's parts lie.
#[derive(Debug, Clone, Copy)]
struct Shape {
    cell: Cell,
    rows: usize,
    columns: usize,
}

impl Shape {
    fn of(head: &[u8], len: u64) -> Option<Shape> {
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
            cell,
            rows,
            columns,
        };
        (shape.at(rows, 0) as u64 == len).then_some(shape)
    }

    fn size(self) -> usize {
        match self.cell {
            Cell::Whole | Cell::Float => 4,
            Cell::Floats => 12,
        }
    }

    /// Where the cell of `row` and `column` starts.
    fn at(self, row: usize, column: usize) -> usize {
        HEAD + NAME * (self.rows + self.columns)
            + 8 * self.columns
            + (row * self.columns + column) * self.size()
    }
}

/// The name that fills a 32-byte field, None when it holds anything but a name and zeros.
fn name(field: &[u8]) -> Option<&str> {
    let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
    let clean = field[..end].iter().all(|c| (0x20..0x7F).contains(c));
    let zeros = field[end..].iter().all(|&c| c == 0);
    (end > 0 && clean && zeros).then(|| std::str::from_utf8(&field[..end]).ok())?
}

/// Whether a file of `len` bytes that starts as `head` is a table: by its header, its length and
/// the names as far as `head` shows them.
pub fn is_table(head: &[u8], len: u64) -> bool {
    size(head, len).is_some()
}

/// The numbers of rows and columns of a table ([`is_table`]).
pub fn size(head: &[u8], len: u64) -> Option<(usize, usize)> {
    let shape = Shape::of(head, len)?;
    let names = &head[HEAD..head.len().min(HEAD + NAME * (shape.rows + shape.columns))];
    let sound = names.chunks_exact(NAME).all(|f| name(f).is_some());
    (sound && names.len() >= NAME).then_some((shape.rows, shape.columns))
}

/// The texts of the header line and of every row, the row's name first.
fn grid(b: &[u8]) -> Result<(Shape, Vec<Vec<String>>), TextError> {
    let shape = Shape::of(b, b.len() as u64)
        .filter(|_| is_table(b, b.len() as u64))
        .ok_or_else(|| bad("no table"))?;
    let label = |i: usize| {
        let at = HEAD + NAME * i;
        name(&b[at..at + NAME]).map(str::to_string)
    };
    let label = |i: usize| label(i).ok_or_else(|| bad("a name is no text"));
    let mut lines = vec![vec![CORNER.to_string()]];
    for column in 0..shape.columns {
        lines[0].push(label(shape.rows + column)?);
    }
    for row in 0..shape.rows {
        let mut line = vec![label(row)?];
        for column in 0..shape.columns {
            let at = shape.at(row, column);
            let float = |i: usize| f32::from_bits(word(b, at + 4 * i).unwrap_or(0)).to_string();
            line.push(match shape.cell {
                Cell::Whole => (word(b, at).unwrap_or(0) as i32).to_string(),
                Cell::Float => float(0),
                Cell::Floats => format!("{} {} {}", float(0), float(1), float(2)),
            });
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
fn cells(line: &str, comma: char) -> Vec<String> {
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

/// The bytes of a cell written as `text`.
fn bytes_of(cell: Cell, text: &str) -> Option<Vec<u8>> {
    let float = |t: &str| t.parse::<f32>().ok().filter(|v| v.is_finite());
    match cell {
        Cell::Whole => text.parse::<i32>().ok().map(|v| v.to_le_bytes().to_vec()),
        Cell::Float => float(text).map(|v| v.to_le_bytes().to_vec()),
        Cell::Floats => {
            let all: Option<Vec<f32>> = text.split_whitespace().map(float).collect();
            let all = all.filter(|v| v.len() == 3)?;
            Some(all.iter().flat_map(|v| v.to_le_bytes()).collect())
        }
    }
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
        let names = if i == 0 { old.len() } else { 1 };
        // the corner is no name of the table
        let from = usize::from(i == 0);
        if let Some(k) = (from..names).find(|&k| new[k] != old[k].trim()) {
            return Err(bad(format!(
                "line {}: “{}” stands where the table has “{}”; names and their order stay",
                i + 1,
                new[k],
                old[k]
            )));
        }
        for k in names..old.len() {
            if new[k] == old[k] {
                continue;
            }
            let bytes = bytes_of(shape.cell, &new[k]).ok_or_else(|| {
                let want = match shape.cell {
                    Cell::Whole => "a whole number",
                    Cell::Float => "a number (with a point, like 1.5)",
                    Cell::Floats => "three numbers with spaces between",
                };
                let column = &grid_name(b, shape, k - 1);
                bad(format!("{row}, {column}: “{}” is not {want}", new[k]))
            })?;
            let at = shape.at(i - 1, k - 1);
            out[at..at + bytes.len()].copy_from_slice(&bytes);
        }
    }
    Ok(out)
}

fn grid_name(b: &[u8], shape: Shape, column: usize) -> String {
    let at = HEAD + NAME * (shape.rows + column);
    name(&b[at..at + NAME]).unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::table_bytes;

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
}
