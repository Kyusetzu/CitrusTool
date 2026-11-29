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

/// The peak is one for the whole binary: its tests run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn blz_broken_stream_allocates_nothing_for_its_claim() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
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

#[test]
fn a_broken_stream_claiming_64_mib_allocates_nothing_without_a_bound() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    use citrustool_archive::container::{self, Stated};
    use citrustool_archive::wrap;
    // a stream of a little over 64 MiB / 9 (the most the footer allows per stream byte), its
    // first token a copy past the end, a claim of 64 MiB
    let stream = (64usize << 20) / 9 + 4096;
    let stream = stream - stream % 4;
    let mut b = vec![0u8; stream];
    b[stream - 1] = 0x80;
    let header = 8u32;
    b.extend(((stream as u32 + header) | (header << 24)).to_le_bytes());
    let delta = (64usize << 20) - (b.len() + 4);
    b.extend((delta as u32).to_le_bytes());
    assert_eq!(blz::footer_of(&b).map(|f| f.plain_len), Some(64 << 20));
    let peak_of = |f: &dyn Fn()| {
        let before = NOW.load(Ordering::SeqCst);
        PEAK.store(before, Ordering::SeqCst);
        f();
        PEAK.load(Ordering::SeqCst) - before
    };
    let unwrap = peak_of(&|| assert_eq!(wrap::unwrap(&b).unwrap().0, None));
    let padded = peak_of(&|| assert_eq!(wrap::unwrap_padded(&b, 0x80).unwrap().0, None));
    let member = peak_of(&|| {
        assert!(
            container::unwrap_member(0, Stated::Packed(wrap::Wrap::Blz), &b)
                .unwrap()
                .is_none()
        )
    });
    // a plain copy of the input is what `unwrap` gives back: no more
    for (what, peak) in [
        ("unwrap", unwrap),
        ("unwrap_padded", padded),
        ("member", member),
    ] {
        assert!(
            peak <= b.len() + (1 << 20),
            "{what}: {peak} bytes allocated"
        );
    }
}
