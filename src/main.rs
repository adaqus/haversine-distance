use clap::Parser;
use proc_macros::profile;
use std::path::PathBuf;

use crate::profiler::print_profiler_report;

mod haversine;
mod json;
mod profiler;

#[derive(Parser)]
#[command(
    version,
    about = "Calculate Haversine distances of pairs of coordinates from a JSON file"
)]
struct Args {
    /// JSON file path with coordinates
    input: PathBuf,
    /// Binary file path with expected Haversine distances
    answers: PathBuf,
}

#[profile]
fn run() {
    let args = Args::parse();

    let input = read_input(&args);
    println!("Input size: {}", input.len());

    let pairs = parse_json(input);
    println!("Pair count: {}", pairs.len());

    let sum = calc_distances(pairs);
    println!("Haversine sum: {}", sum);

    println!("Validation");
    let ref_sum = std::fs::read(args.answers)
        .expect("Could not read answers file")
        .into_iter()
        .rev()
        .take(8)
        .collect::<Vec<u8>>();
    let ref_sum = f64::from_be_bytes(ref_sum.try_into().expect("Could not convert to f64"));
    println!("Reference sum: {}", ref_sum);
    println!("Difference: {}", sum - ref_sum);
}

fn main() {
    // Calibrate once, before profiling starts, so the 200ms sleep is not part of the report.
    let tsc_hz = profiler::tsc_frequency_calibrated();

    let measurement_start = profiler::read_tsc();
    let measurement_end = profiler::read_tsc();

    profiler::begin_profiling();
    run();

    let measurment_ticks = measurement_end - measurement_start;
    let measurment_ns = profiler::ticks_to_ns(measurment_ticks, tsc_hz);

    println!();
    println!("CPU frequency: {} MHz", tsc_hz / 1_000_000);
    println!(
        "TSC read overhead: {} ticks ({} ns)",
        measurment_ticks, measurment_ns
    );

    print_profiler_report(tsc_hz);
}

#[cfg_attr(feature = "profiling", profile)]
fn calc_distances(pairs: Vec<[f64; 4]>) -> f64 {
    let distances = pairs.iter().map(haversine::calculate).collect::<Vec<f64>>();
    distances.iter().sum::<f64>()
}

#[cfg_attr(feature = "profiling", profile)]
fn parse_json(input: Vec<u8>) -> Vec<[f64; 4]> {
    json::parse_pairs(&input).expect("Could not parse pairs")
}

#[cfg_attr(feature = "profiling", profile)]
fn read_input(args: &Args) -> Vec<u8> {
    std::fs::read(args.input.clone()).expect("Could not read file")
}
