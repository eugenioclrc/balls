#![allow(dead_code)]

pub mod program_gen;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

/// A path under the test target directory, unique per process and call.
pub fn scratch_path(name: &str) -> PathBuf {
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("balls-{}-{id}-{name}", std::process::id()))
}

/// Compiles `source` with the CLI. Returns `None` after killing it when it outlives `timeout`.
pub fn run_balls(source: &str, args: &[&str], timeout: Duration) -> Option<Output> {
    let input = scratch_path("input.balls");
    let stdout_path = scratch_path("stdout");
    let stderr_path = scratch_path("stderr");
    fs::write(&input, source).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_balls"))
        .args(args)
        .arg(&input)
        .stdout(Stdio::from(fs::File::create(&stdout_path).unwrap()))
        .stderr(Stdio::from(fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let output = status.map(|status| Output {
        status,
        stdout: fs::read(&stdout_path).unwrap(),
        stderr: fs::read(&stderr_path).unwrap(),
    });
    for path in [input, stdout_path, stderr_path] {
        let _ = fs::remove_file(path);
    }
    output
}

fn env_number<T: std::str::FromStr>(name: &str) -> Option<T> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .parse()
            .unwrap_or_else(|_| panic!("{name} must be a number, got {value:?}")),
    )
}

/// The seed of `BALLS_FUZZ_SEED` (default 1) and `BALLS_FUZZ_CASES` or `default_cases` cases.
pub fn runner(default_cases: u32) -> TestRunner {
    let seed: u64 = env_number("BALLS_FUZZ_SEED").unwrap_or(1);
    let cases = env_number("BALLS_FUZZ_CASES").unwrap_or(default_cases);
    let bytes: Vec<u8> = seed
        .to_le_bytes()
        .iter()
        .copied()
        .cycle()
        .take(32)
        .collect();
    let config = Config {
        cases,
        failure_persistence: None,
        max_shrink_iters: 4096,
        ..Config::default()
    };
    TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &bytes))
}

/// Choice bytes for [`program_gen::build_case`]. Shorter vectors and smaller bytes give smaller
/// programs, so shrinking shrinks the program.
pub fn choices() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..48)
}
