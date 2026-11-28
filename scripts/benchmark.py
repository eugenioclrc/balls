"""Benchmark this checkout against Philogy's compiler on its bundled examples."""

import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from statistics import median
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
PHILOGY = "65b4c04637dc532f18073234443e8beba1e20e3f"
RUNS = 10


def build(checkout):
    target = checkout / "target"
    command = [
        "cargo", "build", "--release", "--locked", "--bin", "balls",
        "--manifest-path", checkout / "Cargo.toml", "--target-dir", target,
    ]
    subprocess.run(command, cwd=ROOT, check=True)
    return target / "release" / "balls"


def measure(binary, args, expected_macros):
    with tempfile.TemporaryFile() as output:
        start = perf_counter()
        with subprocess.Popen([binary, *args], stdout=output, stderr=subprocess.STDOUT) as child:
            # wait4 gives the peak RSS of this invocation, even for very short runs.
            _, status, usage = os.wait4(child.pid, 0)
            elapsed_ms = (perf_counter() - start) * 1000
            child.returncode = os.waitstatus_to_exitcode(status)
        output.seek(0)
        huff = output.read()

    macros = sorted(re.findall(rb"^#define macro (\w+)\(", huff, re.MULTILINE))
    if child.returncode or macros != expected_macros:
        raise RuntimeError(
            f"Invalid compiler output from {child.args}\n{huff.decode(errors='replace')}"
        )
    swaps = len(re.findall(rb"^[ \t]+swap(?:[1-9]|1[0-6])[ \t]*(?://|$)", huff, re.MULTILINE))
    peak_mib = usage.ru_maxrss / (1024**2 if sys.platform == "darwin" else 1024)
    return elapsed_ms, peak_mib, swaps


def summarize(samples):
    times, peaks, swaps = zip(*samples)
    if len(set(swaps)) != 1:
        raise ValueError(f"Emitted SWAP counts varied across runs {swaps}")
    return median(times), median(peaks), swaps[0]


def compare(binaries, source, depth):
    macros = sorted(re.findall(rb"^fn (\w+)", source.read_bytes(), re.MULTILINE))
    assert macros, f"No macros found in {source}"
    for scheduler, flags in [("Guessooor", ["--guess", "0.035"]), ("Dijkstra", ["--dijkstra"])]:
        samples = {binary: [] for binary in binaries}
        args = [source, "--max-stack-depth", str(depth), *flags]
        for run in range(RUNS + 1):
            order = binaries if run % 2 == 0 else reversed(binaries)
            for binary in order:
                sample = measure(binary, args, macros)
                if run:  # The first pair warms both binaries.
                    samples[binary].append(sample)
        (old_ms, old_mib, old_swaps), (new_ms, new_mib, new_swaps) = (
            summarize(samples[binary]) for binary in binaries
        )
        print(
            f"| {source.stem} ({depth}) | {scheduler} | {old_ms:.1f} | {new_ms:.1f} "
            f"| {old_ms / new_ms:.2f}× | {old_mib:.1f} → {new_mib:.1f} "
            f"| {old_swaps} → {new_swaps} |"
        )


def main():
    with tempfile.TemporaryDirectory(prefix="balls-philogy-") as directory:
        upstream = Path(directory)
        subprocess.run(
            ["git", "clone", "--quiet", "--no-checkout", "--no-hardlinks", ROOT, upstream],
            check=True,
        )
        subprocess.run(["git", "checkout", "--quiet", "--detach", PHILOGY], cwd=upstream, check=True)
        binaries = (build(upstream), build(ROOT))
        print("| Example (depth) | Scheduler | Philogy (ms) | Fork (ms) | Speedup | Peak RSS (MiB) | SWAPs |")
        print("|---|---|---:|---:|---:|---:|---:|")
        for name, depth in [("merkle", 1024), ("transfer_ma", 1024), ("permit_ma", 10)]:
            compare(binaries, upstream / "examples" / f"{name}.balls", depth)


if __name__ == "__main__":
    main()
