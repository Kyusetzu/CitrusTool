//! A BLZ file with a sound footer and a broken stream allocates nothing for its claimed plain
//! size: the stream is walked before the output is made. A counting allocator watches the peak.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::blz;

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
fn blz_broken_stream_allocates_nothing_for_its_claim() {
    // no raw prefix, a stream of 1 MiB whose first token (a copy) reaches past the end, a claim
    // of 8 MiB (within the 9 bytes per stream byte the footer allows)
    let stream = 1usize << 20;
    let mut b = vec![0u8; stream];
    b[stream - 1] = 0x80;
    let header = 8u32;
    b.extend(((stream as u32 + header) | (header << 24)).to_le_bytes());
    let delta = (8usize << 20) - (b.len() + 4);
    b.extend((delta as u32).to_le_bytes());
    assert!(
        blz::footer_of(&b).is_some(),
        "the test needs a sound footer"
    );
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    assert!(blz::decompress(&b).is_err());
    let peak = PEAK.load(Ordering::SeqCst) - before;
    assert!(peak < 1 << 20, "{peak} bytes allocated");
}
