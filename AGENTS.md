# Repository Guidelines

## Project Structure

BALLS is a Rust 2021 compiler that turns a low-level EVM DSL into Huff macros using stack scheduling.

- `src/main.rs` is the CLI entry point. `src/lib.rs` exposes the compiler library.
- `src/parser/` tokenizes and parses BALLS. `src/transformer/` validates programs, defines built-in opcode dependencies, and builds the intermediate representation.
- `src/scheduling/` searches for stack instruction sequences. `src/huff_formatter.rs` emits Huff with stack comments.
- `examples/` contains sample `.balls` programs and Huff files. `tests/fixtures/` holds compiler regression inputs and Huff assertions.

## Build and Development

- `cargo build --locked` builds the library and the `balls` binary with the checked-in lockfile.
- `cargo run --locked -- examples/just_dup.balls` compiles a small example and prints its Huff. Add `--dijkstra` to exercise the alternate scheduler. Use small inputs for Dijkstra, since its search can be slow.
- `cargo fmt --all --check` checks formatting. Run `cargo fmt --all` to apply it.
- `cargo clippy --workspace --lib --examples --tests --benches --all-features` runs the same lint check as CI.

## Coding Style

Use rustfmt with four-space indentation. Use `snake_case` for Rust functions and modules and `PascalCase` for types. Follow nearby BALLS examples for DSL names, such as `TRANSFER` for a macro and `to_bal` for a local. Keep generated Huff on stdout and send CLI diagnostics to stderr.

## Testing

Run `cargo test --locked` for Rust unit and integration tests. Use descriptive behavior-based names such as `diff_preserves_operand_order`. Put compiler and scheduler regressions in `tests/compiler.rs` and CLI regressions in `tests/cli.rs`. For changes to generated code, put Huff Neo's `hnc` on PATH and run `cargo test --locked --test cli huff_neo_executes_generated_code -- --ignored` to execute the generated macros with both schedulers.

## Commits and Pull Requests

Use short, imperative commit subjects, such as `Validate the maximum formatter width`. In pull requests, summarize the behavior change and list the checks you ran. Link a related issue when available. Include a small BALLS input and the relevant Huff output when changing code generation.
