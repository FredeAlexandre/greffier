//! The counting allocator measures what a closure holds at its peak, not what was live before it
//! nor what it already freed. A single test: the counters are the process's.

use greffier_measure::{Counting, heap};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn the_peak_is_what_the_closure_holds_at_once() {
    let before = vec![0u8; 4_000_000];

    let ((), h) = heap(|| {
        let a = vec![1u8; 1_000_000];
        drop(std::hint::black_box(a));
        let b = vec![2u8; 2_000_000];
        drop(std::hint::black_box(b));
    });

    assert!((2_000_000..2_000_100).contains(&h.peak_bytes), "{h:?}");
    assert_eq!(h.allocations, 2);
    drop(before);

    let (v, h) = heap(|| (0..1000).collect::<Vec<u64>>());
    assert!(h.peak_bytes >= 8000, "{h:?}");
    assert_eq!(v.len(), 1000);
}
