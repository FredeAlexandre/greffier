//! The heap of the conversion to 16 kHz grows with the recording: on 10 minutes of 48 kHz mono, at
//! most the 16 kHz floats (38 MB) and the 16-bit result (19 MB) at once, plus a margin. A copy of
//! the input, or a buffer kept for nothing, goes beyond. A single test: the counters are the
//! process's.

use greffier_engines::resampling::{resample, to_16_bit};
use greffier_measure::{Counting, heap};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn converting_ten_minutes_holds_at_most_the_two_outputs() {
    let input = vec![0.25f32; 48_000 * 600];

    let (samples, h) = heap(|| to_16_bit(&resample(&input, 48_000, 16_000)));

    assert_eq!(samples.len(), 16_000 * 600);
    let outputs = 16_000 * 600 * (4 + 2);
    assert!(h.peak_bytes < outputs + 1_000_000, "peak {} MB for {} MB of outputs", h.peak_bytes / 1_000_000, outputs / 1_000_000);
}
