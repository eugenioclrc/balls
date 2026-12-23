# BALLS

**Bytecode Assembler with Low-Level Scheduling** is an experimental compiler for Huff authors.
You write EVM operations using named values. BALLS chooses their evaluation order and inserts
`DUP`, `SWAP` and `POP` instructions to put the operands in place. Each function becomes a Huff
macro with a comment showing the stack after each instruction.

[Quick start](#quick-start) · [When to use it](#when-to-use-balls) · [Schedulers](#choosing-a-scheduler) · [Benchmark](#benchmark-against-philogys-balls) · [SWAP proofs](#proving-the-minimum-number-of-swaps) · [Examples](examples/)

This one-line macro asks for a second copy of `b`. [BALLS source](examples/just_dup.balls)

```text
fn DUP_STUFF(a, b) -> (a, b, b) {}
```

BALLS emits two instructions. Read each stack comment with the top on the right. `dup2` copies
`b`, then `swap1` puts `a` back on top.

```huff
#define macro DUP_STUFF() = takes(2) returns(3) {
    // takes:                      [b, a]
    dup2                        // [b, a, b]
    swap1                       // [b, b, a]
    // returns:                    [b, b, a]
}
```

A larger macro shows what you stop tracking by hand. This ERC-20 transfer names every value and
never mentions the stack. [BALLS source](examples/transfer_ma.balls)

```text
// EXTERNAL
extern _REQUIRE_NOT() stack(1, 0) reads(CONTROL_FLOW)

// Define actual code
fn TRANSFER(error) -> () {
    // Define some variables
    to = calldataload(0x04)
    amount = calldataload(0x24)

    // Get from balance.
    from_bal = sload(caller())

    // Check from balance and error.
    insufficient_bal = gt(amount, from_bal)
    error' = or(insufficient_bal, error)
    _REQUIRE_NOT(error')

    // Update from balance.
    new_from_bal = sub(from_bal, amount)
    sstore(caller(), new_from_bal)

    // Update to balance.
    to_bal = sload(to)
    new_to_bal = add(to_bal, amount)
    sstore(to, new_to_bal)

    // Return success (1).
    mstore(0, 1)
    return(0, msize())
}
```

BALLS schedules it with one `swap1`. It evaluates `gt(amount, from_bal)` as `lt` because the
operands are already in that order. It also moves `_REQUIRE_NOT` after the storage writes, which is
safe when that macro reverts on failure.

```huff
#define macro TRANSFER() = takes(1) returns(0) {
    // takes:                      [error]
    0x24                        // [error, 0x24]
    calldataload                // [error, amount]
    caller                      // [error, amount, caller()]
    sload                       // [error, amount, from_bal]
    0x4                         // [error, amount, from_bal, 0x4]
    calldataload                // [error, amount, from_bal, to]
    dup1                        // [error, amount, from_bal, to, to]
    dup4                        // [error, amount, from_bal, to, to, amount]
    dup4                        // [error, amount, from_bal, to, to, amount, from_bal]
    sub                         // [error, amount, from_bal, to, to, new_from_bal]
    caller                      // [error, amount, from_bal, to, to, new_from_bal, caller()]
    sstore                      // [error, amount, from_bal, to, to]
    sload                       // [error, amount, from_bal, to, to_bal]
    dup4                        // [error, amount, from_bal, to, to_bal, amount]
    add                         // [error, amount, from_bal, to, new_to_bal]
    swap1                       // [error, amount, from_bal, new_to_bal, to]
    sstore                      // [error, amount, from_bal]
    lt                          // [error, insufficient_bal]
    or                          // [error']
    _REQUIRE_NOT()              // []
    0x1                         // [0x1]
    0x0                         // [0x1, 0x0]
    mstore                      // []
    msize                       // [msize()]
    0x0                         // [msize(), 0x0]
    return                      // []
    // returns:                    []
}
```

## Quick start

With Rust and Cargo installed, build the CLI from this fork and compile the first example.

```sh
git clone https://github.com/eugenioclrc/balls.git
cd balls
cargo install --locked --path .
balls examples/just_dup.balls
```

Huff goes to stdout and diagnostics go to stderr, so you can redirect the transfer macro into a file.

```sh
balls examples/transfer_ma.balls > transfer.huff
```

To update an existing Huff template in place, pass `--output-path FILE`. BALLS replaces the
region between `// balls-insert-start` and `// balls-insert-end`. [Merkle template](examples/merkle.huff)

## When to use BALLS

BALLS fits straight-line Huff macros that juggle several values, such as a transfer or a permit.
Pick something else in these cases.

- **Loops and branches.** The language has no `if`, loops or jump labels. Write the control flow in
  Huff and call BALLS macros from it, as the [Merkle template](examples/merkle.huff) does.
- **Very short macros.** When you can see the stack order at a glance, plain Huff is simpler.
- **Lowest gas at any cost.** The schedulers minimize `SWAP` instructions and do not count `DUP`,
  `POP` or the gas of other opcodes. Measure the result if gas is the goal.
- **Whole contracts.** Solidity and Yul handle control flow and stack layout for you. BALLS only
  emits macros, and you still need a Huff compiler to get bytecode.

## Choosing a scheduler

| Mode | CLI option | When to use it |
|---|---|---|
| Guessooor | Default | Get a schedule quickly. It runs Dijkstra's search with a limit and falls back to a heuristic for harder macros. |
| Dijkstra | `--dijkstra` | Find the fewest SWAPs in the backward scheduler's action graph, however long it takes. |
| SWAP proof | `--prove-swaps --max-stack-depth N` | Find the minimum SWAP count at a chosen depth. The forward oracle can produce a certificate for an independent check. |

Dijkstra's search is an A*. A lower bound on the remaining SWAPs guides it, and states of equal cost
expand on all cores. Macros that need many SWAPs or drop many inputs can still take long.

The default mode stops that search after about 100,000 expansions, roughly 0.1 s. Below the limit
its schedule has as few SWAPs as Dijkstra's. Above it, the heuristic can need more. `--guess` tunes
only the heuristic (default `0.035`). Larger values favor speed and can produce more swaps.

Guessooor and Dijkstra schedule the macros of a file in parallel. `RAYON_NUM_THREADS` limits the
threads without changing the output. Both default to the EVM stack limit of 1,024. A smaller limit
can shorten the search and can also rule out valid schedules. Use `--verbose` to see how many
states the scheduler explored and how much time it spent on each macro. After a fallback, it reports
only the heuristic search.

```sh
balls --dijkstra --max-stack-depth 10 --verbose examples/permit_ma.balls
```

## Benchmark against Philogy's BALLS

On `permit_ma` at depth 10, Dijkstra in BALLS 0.0.7 takes **6.6 ms** against **247.8 ms** for Philogy's 0.0.1.
That is 97% less compile time and 99% less peak memory. Both compilers
emitted two `SWAP` instructions. [Upstream revision 65b4c04](https://github.com/Philogy/balls/commit/65b4c04637dc532f18073234443e8beba1e20e3f)

| Example (depth) | Scheduler | Philogy (ms) | Fork (ms) | Speedup | Peak RSS (MiB) | SWAPs |
|---|---|---:|---:|---:|---:|---:|
| merkle (1024) | Guessooor | 7.7 | 6.7 | 1.14× | 17.0 → 4.4 | 3 → 3 |
| merkle (1024) | Dijkstra | 6.9 | 5.9 | 1.18× | 19.3 → 4.4 | 3 → 3 |
| transfer_ma (1024) | Guessooor | 6.9 | 6.3 | 1.08× | 18.3 → 4.4 | 1 → 1 |
| transfer_ma (1024) | Dijkstra | 10.1 | 5.8 | 1.73× | 55.6 → 4.4 | 1 → 1 |
| permit_ma (10) | Guessooor | 9.8 | 7.1 | 1.38× | 30.6 → 4.7 | 3 → 2 |
| permit_ma (10) | Dijkstra | 247.8 | 6.6 | 37.45× | 342.2 → 4.7 | 2 → 2 |

The fork skips Dijkstra states that cannot lead to a cheaper schedule, packs the queued ones and
expands states of equal cost in parallel. It also preserves memory dependencies across internal
calls, supports Huff Neo's `__ERROR` as a stack value, and can certify the minimum SWAP count for a
macro's intermediate representation at a given depth.

Both compilers ran the same upstream examples on an Apple M4 Pro with macOS 27.2.1 and
rustc 1.101.0-nightly. CLI wall time (including startup) and peak resident memory are medians of ten runs
after one warm-up per binary, alternating which ran first. Other programs were running on the machine. Guessooor used its default factor of
0.035. Arrows show Philogy → fork. SWAP counts cover the emitted Huff before macro expansion.

To reproduce from a full clone, run the benchmark with Python 3.9+ on macOS or Linux. It builds
both binaries with `cargo build --release --locked`.

```sh
python3 scripts/benchmark.py
```

## Working with Huff

Arguments in `<>` are inline Huff macro arguments, and arguments in `()` come from the stack. The
permit example calls `_LOAD_ADDRESS<0x10>()` with an inline offset. [Permit source](examples/permit_ma.balls)

BALLS writes a literal `0` as `0x0`. Huff Neo assembles it as `PUSH0` by default, and as `PUSH1 0x00`
when you target an EVM version before Shanghai, such as `hnc -e paris`.

An external Huff macro declares its stack effect and which operations can move across the call.
[Transfer source](examples/transfer_ma.balls)

```text
extern _REQUIRE_NOT() stack(1, 0) reads(CONTROL_FLOW)
```

`stack(1, 0)` declares one stack input and zero outputs. Reading `CONTROL_FLOW` keeps the call ordered
with respect to instructions that write it, such as `return`.

For a Huff Neo custom error, define `#define error PanicError(uint256)` in Huff. Pass
`__ERROR(PanicError)` on the stack, as in `REQUIRE_WITH(x, __ERROR(PanicError))`. The builtin
pushes the selector in the high bytes of the word. [Compiler fixture](tests/fixtures/compiler_semantics.balls)

For a macro declared as `extern REQUIRE(err) stack(1, 0)`, `REQUIRE<OVERFLOW_ERR>(ok)` passes
a declared `const OVERFLOW_ERR` by name. You can also write `REQUIRE<__FUNC_SIG("Overflow()")>(ok)`.
Both forms pass `ok` on the stack and the macro argument inline. Huff Neo resolves the constant or selector.

### Dependencies

Two independent `sload` operations can trade places between the same writes to `STORAGE`.
Each read must follow the first write and precede the next one.

```mermaid
flowchart LR
    first["sstore(k, firstValue)"] --> a["sload(a)"]
    first --> b["sload(b)"]
    a --> nextWrite["sstore(k, nextValue)"]
    b --> nextWrite
```

BALLS tracks these read and write effects through internal calls. For external macros, declare
their effects with `reads(...)` and `writes(...)` after `stack(...)`. A `fn` can declare them too,
and BALLS adds the effects of the calls in its body. [Built-in opcodes and dependencies](src/transformer/std_evm.rs)

```text
extern _WOWIIEE(x, y, z) stack(3, 1) reads(CONTROL_FLOW) writes(STORAGE)
```

- `reads(X)` keeps the call after the last write to `X`. Reads between the same two writes can
  trade places.
- `writes(X)` keeps the call after the last write to `X` and after every read since that write.
  Writes to `X` never trade places, so `writes(X)` already orders the call against reads of `X`.
  Listing a name in both `reads` and `writes` is an error.

The built-in names are `STORAGE`, `TRANSIENT`, `MEMORY`, `MEMSIZE`, `RECEIPT_LOGS`, `BALANCES`,
`CODE`, `RETURNDATA` and `CONTROL_FLOW`. Declare your own with `dependency LOCK` at the top level.
Any other name is an error.

An external macro that writes state, such as `writes(MEMORY)`, should also declare
`reads(CONTROL_FLOW)`. Without it, BALLS can schedule the call after a `jump` or `jumpi`, and the
jump skips the write. The built-in opcodes that write state already read `CONTROL_FLOW`.

## Proving the minimum number of SWAPs

Proof mode counts `SWAP` instructions in each emitted macro body before call expansion. The
model executes each intermediate-representation (IR) computation once, respects its dependencies,
and permits legal legacy EVM `SWAP`, `DUP` and `POP` instructions up to the chosen stack depth.
It treats calls as atomic operations with their declared stack effects.

Generate a proof bundle for each macro in the fixture, then independently verify `EX` against
the source. The verifier prints `verified EX: optimal depth=5 swaps=1` on stderr.

```sh
proof_dir=$(mktemp -d)
balls --prove-swaps --max-stack-depth 5 --proof-dir "$proof_dir/oracle" tests/fixtures/min_swaps.balls
balls --verify-swap-proof "$proof_dir/oracle/EX" tests/fixtures/min_swaps.balls
```

- `optimal` means a replayed schedule matches a proved lower bound.
- `unproven` reports the bounds reached within the search or solver budget.
- `infeasible` means no legal schedule fits the chosen depth under this model.

<details>
<summary>Oracle limits, SAT certificates and the HuffSwap benchmark</summary>

### Oracle limits and seeds

The default oracle uses a 0–1 deque and visits up to 100,000 distinct states per macro.
`--proof-dir` creates a fresh subdirectory per macro for the IR binding, the witness and,
for an optimal oracle result, the closure certificate. A search that finds no witness exits
before emitting Huff.

To reuse the witnesses from the example above, point `--proof-seed` at their parent directory.
BALLS replays each `MACRO/witness.steps` file before use. With a zero-state budget, both fixture
macros emit their one-swap schedules and report `unproven` with bounds `0..=1`.

```sh
balls --prove-swaps --max-stack-depth 5 --proof-max-states 0 \
  --proof-seed "$proof_dir/oracle" tests/fixtures/min_swaps.balls
```

### SAT backend

Put `cadical` and `drat-trim` on `PATH`. The SAT backend takes an upper bound from the oracle
or a supplied witness and checks whether one fewer swap is possible. For a positive certified
cost it saves the final DIMACS query and DRAT proof. A zero-swap schedule is certified by replay.

```sh
balls --prove-swaps --proof-backend sat --max-stack-depth 5 \
  --proof-seed "$proof_dir/oracle" --proof-dir "$proof_dir/sat" tests/fixtures/min_swaps.balls
balls --verify-swap-proof "$proof_dir/sat/EX" tests/fixtures/min_swaps.balls
```

The verifier reconstructs the query from the source and checks the witness and proof. If a
resource limit or solver failure prevents certification, the result stays `unproven`. The
integration suite uses CaDiCaL 2.1.3 (`f13d74439a5b5c963ac5b02d05ce93a8098018b8`) and
drat-trim (`2e3b2dc0ecf938addbd779d42877b6ed69d9a985`).

### HuffSwap benchmark

This suite checks `_CALC_AMOUNT_IN` at depth 4 and then 74 HuffSwap macros at depth 16.
Use Python 3 on Unix and a checkout at the pinned revision. Run the oracle first to collect
seeds for SAT. [HuffSwap benchmark revision](https://github.com/eugenioclrc/huffswap-v2-core/tree/ccdd372d0a1f38a41e01c593255951f10a98660a)

```sh
export BALLS_HUFFSWAP_DIR=/path/to/huffswap-v2-core
export BALLS_HUFFSWAP_RESULTS="$(mktemp -d)"
cargo test --release --locked --test huffswap_exact huffswap_oracle_benchmark -- --ignored --nocapture
cargo test --release --locked --test huffswap_exact huffswap_sat_benchmark -- --ignored --nocapture
```

The results directory contains per-macro logs, witnesses and tab-separated results. To compare
a two-phase scheduler, set `BALLS_HUFFSWAP_ANYTIME_BIN` to an executable that accepts
`SOURCE MACRO DEPTH` and prints `witness.steps` text to stdout.

For EVM validation, splice the selected `macro.huff` bodies into a copy of HuffSwap, preserving
the handwritten regions. Rebuild the combined Huff from its templates, assemble the pair and
mocks with `hnc -e paris`, and update the embedded pair creation bytecode in the copy. Run the
Foundry tests with the same compiler and EVM version to check the macros' declared effects.

</details>

## Development

```sh
cargo test --locked
cargo fmt --all --check
cargo clippy --workspace --lib --examples --tests --benches --all-features
```

With Huff Neo's `hnc` on `PATH`, run `cargo test --locked --test cli huff_neo_executes -- --ignored`
to execute generated Huff and proof witnesses. With the SAT tools installed, run
`cargo test --locked --test exact_sat -- --ignored` to check the certificates.

The CLI in `src/main.rs` runs a program through these modules in order. `src/proof.rs` handles proof bundles.

| Path | Role |
|---|---|
| `src/parser/` | Turns source text into tokens and a syntax tree, and prints diagnostics |
| `src/transformer/` | Validates the program, defines the built-in opcodes and builds the dependency graph |
| `src/scheduling/` | Searches backward from the final stack for `DUP`, `SWAP` and `POP` steps. `exact.rs` and `exact/` hold the SWAP proofs |
| `src/huff_formatter.rs` | Prints the steps as Huff with stack comments |

BALLS was originally written by Philippe Dumonet (Philogy). [Original project](https://github.com/Philogy/balls) · [MIT license](LICENSE)
