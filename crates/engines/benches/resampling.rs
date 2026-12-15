//! Converting a recording's audio to 16 kHz for whisper (`audio::mixing` after decoding): the time
//! and the heap of `resample` then `to_16_bit`, on 1 and 10 minutes of 48 kHz mono (a 440 Hz
//! sine). The decoded input itself (115 MB for 10 minutes) is allocated before, outside the
//! measure.

use greffier_engines::resampling::{resample, to_16_bit};
use greffier_measure::{Bench, Counting};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn main() {
    let mut bench = Bench::new("resampling");
    for minutes in [1, 10] {
        let input: Vec<f32> = (0..48_000 * 60 * minutes).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin()) as f32).collect();
        bench.scenario("resampling/48k-to-16k", &[("minutes", minutes as f64)], 5, || to_16_bit(&resample(&input, 48_000, 16_000)));
    }
    bench.finish();
}
