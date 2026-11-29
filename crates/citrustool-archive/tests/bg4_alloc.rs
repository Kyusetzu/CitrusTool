//! A hostile BG4 whose 8,192 entries share one name of about 147 KB is refused by detection and
//! listing without allocating for its names one by one (over 1 GiB). A counting allocator
//! watches the peak.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::testing::bg4_shared_name;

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

#[test]
fn bg4_shared_long_name_allocates_little() {
    let b = bg4_shared_name(8192, 147_400);
    assert!(
        b.len() <= container::HEAD,
        "the test needs a header detection sees whole"
    );
    let len = b.len() as u64;
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    assert_eq!(container::detect(&b, len), None);
    assert!(container::list(Kind::Bg4, &mut Cursor::new(&b), len).is_err());
    let peak = PEAK.load(Ordering::SeqCst) - before;
    assert!(peak < 4 << 20, "{peak} bytes allocated");
}
