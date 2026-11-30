//! Hostile CPK size tables are refused while listing without allocating per claimed row or
//! searching the columns per cell: a table may claim a million rows in a few bytes when its
//! size cells are constants (rows of no length), or carry thousands of dummy columns. A counting
//! allocator watches the peak.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::cpk;
use citrustool_archive::utf::{self, Cell, Col, Storage, Type};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(now, Ordering::SeqCst);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::SeqCst);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The peak bytes allocated while `f` runs, beyond what was held before.
fn peak_of(f: impl FnOnce()) -> usize {
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    f();
    PEAK.load(Ordering::SeqCst) - before
}

fn refused(b: &[u8]) {
    let len = b.len() as u64;
    assert!(cpk::read_head(b, len).is_err());
    assert_eq!(container::detect(b, len), None);
    assert!(container::list(Kind::Cpk, &mut Cursor::new(b), len).is_err());
}

/// A million rows of constant size cells: a table of a few hundred bytes.
#[test]
fn constant_size_cells_are_refused_with_little_memory() {
    let constant = |n: &str, ty| Col::new(n, Storage::Constant, ty, vec![Cell::Int(1)]);
    let table = utf::build(
        "CpkItocL",
        &[
            constant("ID", Type::U16),
            constant("FileSize", Type::U16),
            constant("ExtractSize", Type::U16),
        ],
        1_000_000,
    );
    let b = cpk::build_with_data_l(&[], table);
    assert!(b.len() < 4096, "{} bytes", b.len());
    let peak = peak_of(|| refused(&b));
    assert!(peak < 1 << 20, "{peak} bytes allocated");
}

/// A million claimed rows behind thousands of zero columns: refused before any row is read.
#[test]
fn many_columns_and_rows_are_refused_with_little_memory() {
    let mut cols: Vec<Col> = (0..5000)
        .map(|i| Col::new(&format!("c{i}"), Storage::Zero, Type::U8, vec![]))
        .collect();
    for n in ["ID", "FileSize", "ExtractSize"] {
        cols.push(Col::new(
            n,
            Storage::Constant,
            Type::U16,
            vec![Cell::Int(0)],
        ));
    }
    let b = cpk::build_with_data_l(&[], utf::build("CpkItocL", &cols, 1_000_000));
    assert!(b.len() < 64 << 10, "{} bytes", b.len());
    // a search of the columns per cell takes seconds here; refused before any row it is instant
    let started = std::time::Instant::now();
    let peak = peak_of(|| refused(&b));
    assert!(peak < 4 << 20, "{peak} bytes allocated");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

/// Per-row cells whose IDs repeat: the rows stop at the first repeat, not after all of them.
#[test]
fn a_repeated_id_stops_the_rows() {
    let n = 50_000;
    let per_row = |name: &str, f: &dyn Fn(usize) -> u64| {
        Col::new(
            name,
            Storage::PerRow,
            Type::U16,
            (0..n).map(|r| Cell::Int(f(r))).collect(),
        )
    };
    let table = utf::build(
        "CpkItocL",
        &[
            per_row("ID", &|_| 0),
            per_row("FileSize", &|_| 1),
            per_row("ExtractSize", &|_| 1),
        ],
        n,
    );
    let b = cpk::build_with_data_l(&[], table);
    // a vector of entries for every row would take n × 80 bytes and more
    let peak = peak_of(|| refused(&b));
    assert!(peak < 1 << 20, "{peak} bytes allocated");
}

/// A table of one row may keep its ID and sizes as constants or zero: its cells are its own.
#[test]
fn one_row_may_keep_its_cells_as_constants() {
    let table = utf::build(
        "CpkItocL",
        &[
            Col::new("ID", Storage::Zero, Type::U16, vec![]),
            Col::new("FileSize", Storage::Constant, Type::U16, vec![Cell::Int(0)]),
            Col::new(
                "ExtractSize",
                Storage::Constant,
                Type::U16,
                vec![Cell::Int(0)],
            ),
        ],
        1,
    );
    let b = cpk::build_with_data_l(&[], table);
    // its row reads: what refuses this synthetic file is only its header's file count of 0
    let e = cpk::read_head(&b, b.len() as u64).unwrap_err().to_string();
    assert!(e.contains("Files does not count the members"), "{e}");
}

/// Two members of one size may keep their sizes as one constant: both read, and a rebuild keeps
/// it or refuses to change it for one member alone.
#[test]
fn a_shared_size_constant_is_kept_or_refused() {
    use std::collections::BTreeMap;
    let a: &[u8] = b"abcd";
    let b: &[u8] = b"wxyz";
    let table = utf::build(
        "CpkItocL",
        &[
            Col::new(
                "ID",
                Storage::PerRow,
                Type::U16,
                vec![Cell::Int(1), Cell::Int(0)],
            ),
            Col::new("FileSize", Storage::Constant, Type::U16, vec![Cell::Int(4)]),
            Col::new(
                "ExtractSize",
                Storage::Constant,
                Type::U16,
                vec![Cell::Int(4)],
            ),
        ],
        2,
    );
    let spec = |stored| cpk::Spec {
        stored,
        extract: 4,
        wide: false,
    };
    let file = cpk::build_with_data_l(&[spec(a), spec(b)], table);
    let len = file.len() as u64;
    let c = cpk::read_head(&file, len).unwrap();
    assert_eq!(c.entries.len(), 2);
    assert!(c.entries.iter().all(|e| e.shared && e.file_size == 4));
    let rebuild = |new: &[u8]| {
        let mut out = Vec::new();
        let replace = BTreeMap::from([("1".to_string(), new.to_vec())]);
        container::rebuild(Kind::Cpk, &mut Cursor::new(&file), &replace, &mut out).map(|_| out)
    };
    // the same size: rewritten, the other member kept
    let out = rebuild(b"WXYZ").unwrap();
    assert_eq!(&out[out.len() - 4..], b"WXYZ");
    // another size would change both members' sizes: refused
    let e = rebuild(b"longer").unwrap_err().to_string();
    assert!(e.contains("constant"), "{e}");
}
