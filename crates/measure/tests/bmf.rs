//! The scenarios' results in Bencher Metric Format: one entry per scenario and parameters. A single
//! test: the counters are the process's.

use greffier_measure::{Bench, Counting};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn each_parameter_set_is_an_entry_of_its_scenario() {
    let mut bench = Bench::new("sizes");
    for size in [1, 10] {
        bench.scenario("sizes/vec", &[("kilobytes", size as f64)], 2, || vec![0u8; size * 1000]);
    }
    bench.scenario("sizes/nothing", &[], 1, || ());

    let bmf = bench.bmf();

    let vec = bmf["sizes/vec"].as_array().unwrap();
    assert_eq!(vec.len(), 2);
    assert_eq!(vec[1]["parameters"], serde_json::json!({ "kilobytes": 10 }));
    assert!(vec[1]["measures"]["peak-heap"]["value"].as_f64().unwrap() >= 10_000.0, "{bmf}");
    let latency = &vec[0]["measures"]["latency"];
    assert!(latency["lower_value"].as_f64() <= latency["value"].as_f64() && latency["value"].as_f64() <= latency["upper_value"].as_f64(), "{bmf}");
    assert!(bmf["sizes/nothing"][0].get("parameters").is_none(), "{bmf}");
}
