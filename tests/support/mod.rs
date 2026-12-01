#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn scratch_path(name: &str) -> PathBuf {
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
