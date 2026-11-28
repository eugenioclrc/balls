# Bytecode Assembler \w Low-Level Scheduling (BALLS)

This repo is meant to be a proof of concept, investigating whether it's feasible to use exhaustive
searching for optimal stack scheduling for EVM programs.

Stack scheduling is the process of turning a sequence of variable assignments into stack
manipulating instructions. Unlike traditional, register-based ISAs, the EVMs stack based nature
doesn't map very well to assignments.

## Benchmark against Philogy's BALLS

On `permit_ma` at stack depth 10, version 0.0.2 cut Dijkstra's compile time by 75% and peak
memory by 90% compared with Philogy's 0.0.1. Both compilers emitted two `SWAP` instructions.
[Upstream revision 65b4c04](https://github.com/Philogy/balls/commit/65b4c04637dc532f18073234443e8beba1e20e3f).

This fork packs queued Dijkstra states, preserves memory dependencies across internal calls and
supports Huff Neo's `__ERROR` as a stack value. Its `--prove-swaps` mode can certify the minimum
`SWAP` count for a macro's intermediate representation at the chosen stack depth.

| Example (depth) | Scheduler | Philogy (ms) | Fork (ms) | Speedup | Peak RSS (MiB) | SWAPs |
|---|---|---:|---:|---:|---:|---:|
| merkle (1024) | Guessooor | 5.9 | 4.3 | 1.39× | 17.1 → 4.0 | 3 → 3 |
| merkle (1024) | Dijkstra | 5.7 | 4.3 | 1.32× | 19.4 → 3.6 | 3 → 3 |
| transfer_ma (1024) | Guessooor | 5.4 | 4.2 | 1.29× | 18.4 → 4.1 | 1 → 1 |
| transfer_ma (1024) | Dijkstra | 8.5 | 3.9 | 2.16× | 55.4 → 3.5 | 1 → 1 |
| permit_ma (10) | Guessooor | 9.9 | 6.8 | 1.47× | 30.7 → 6.6 | 3 → 3 |
| permit_ma (10) | Dijkstra | 263.0 | 65.5 | 4.02× | 342.3 → 34.6 | 2 → 2 |

Both binaries compiled the same upstream examples on an Apple M4 Pro with macOS 27.2.1 and
rustc 1.99.1. CLI wall time (including startup) and peak resident memory are medians of 10 runs
after one warm-up per binary, alternating which ran first. Guessooor used its default factor of
0.035. Arrows show Philogy → fork. `SWAP` counts cover the emitted Huff before macro expansion.

To reproduce, run the benchmark from a full clone with Python 3.9+ on macOS or Linux. It builds
both binaries with `cargo build --release --locked`.

```sh
python3 scripts/benchmark.py
```

## Guide

**Installation**

1. Clone repo (`git clone https://github.com/eugenioclrc/balls.git`)
2. `cd balls`
3. `cargo install --path .`

**Run**

`balls -h`

## Example

**ERC20 `transfer(address to, uint256 amount)` method**


Code:

```yul
// EXTERNAL
extern _REQUIRE_NOT() stack(1, 0) reads(CONTROL_FLOW)

// Define actual code
fn TRANSFER<z0>(error) -> () {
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
    mstore(z0, 1)
    return(z0, msize())
}
```

Compile with `balls ./examples/transfer_ma.balls -d` (`-d` uses the Dijkstra scheduler).

Result:


```huff
#define macro TRANSFER(z0) = takes(1) returns(0) {
    // takes:                      [error]
    0x24                        // [error, 0x24]
    calldataload                // [error, amount]
    caller                      // [error, amount, caller()]
    sload                       // [error, amount, from_bal]
    0x1                         // [error, amount, from_bal, 0x1]
    <z0>                        // [error, amount, from_bal, 0x1, z0]
    0x4                         // [error, amount, from_bal, 0x1, z0, 0x4]
    calldataload                // [error, amount, from_bal, 0x1, z0, to]
    dup5                        // [error, amount, from_bal, 0x1, z0, to, amount]
    dup2                        // [error, amount, from_bal, 0x1, z0, to, amount, to]
    dup7                        // [error, amount, from_bal, 0x1, z0, to, amount, to, amount]
    dup7                        // [error, amount, from_bal, 0x1, z0, to, amount, to, amount, from_bal]
    sub                         // [error, amount, from_bal, 0x1, z0, to, amount, to, new_from_bal]
    caller                      // [error, amount, from_bal, 0x1, z0, to, amount, to, new_from_bal, caller()]
    sstore                      // [error, amount, from_bal, 0x1, z0, to, amount, to]
    sload                       // [error, amount, from_bal, 0x1, z0, to, amount, to_bal]
    add                         // [error, amount, from_bal, 0x1, z0, to, new_to_bal]
    swap1                       // [error, amount, from_bal, 0x1, z0, new_to_bal, to]
    sstore                      // [error, amount, from_bal, 0x1, z0]
    mstore                      // [error, amount, from_bal]
    lt                          // [error, insufficient_bal]
    or                          // [error']
    _REQUIRE_NOT()              // []
    msize                       // [msize()]
    <z0>                        // [msize(), z0]
    return                      // []
    // returns:                    []
}
```

What this code does on a high-level:
- Expects an external huff macro `_REQUIRE_NOT` that takes 0 inlined arguments, consumes 1 stack
    value and pushes 0 values, that's dependent on the `CONTROL_FLOW` dependency meaning that it
    shouldn't be rearranged after e.g. a `stop`, `revert` or `return`
- Defines a Huff macro `TRANSFER` that takes 1 inlined argument `z0` and pops 1 stack value
  referencing it as `"error"`

## Extra Tips

**Default**

By default BALLS will run using the "Guessooor" scheduling algorithm, it runs quite quickly even on
unconstrained schedules but _is not guaranteed to result in the optimal scheduling_. To tune the
likelihood the result approaches the optimal scheduling you can play around with the `--guess`
parameter. Lower will make the scheduler run slower but be more likely to output an optimal result,
higher values will make the scheduling run faster with worse results.

**Running the Dijkstra Scheduler**

`--dijkstra` searches the existing backward scheduler's action graph. Its search can be slow on
larger macros such as [`examples/permit_ma.balls`](./examples/permit_ma.balls). The forward proof
mode covers all legal stack operations under the selected IR model.

**Constraining the search**

To speed up any of the above searches you may constrain the max stack depth that the program is
allowed to have at any point. The default value is the EVM's max stack depth of 1024. Too low of
a value may result in a stack-too-deep error. Constraining can allow Dijkstra to terminate in
reasonable times for larger examples such as `permit_ma.balls`.

A lower depth can exclude schedules that are available at a higher depth.

**Custom errors**

`__ERROR(PanicError)` emits Huff Neo's builtin, which pushes the error selector in the high bytes
of the word. Define the error in Huff with `#define error PanicError(uint256)`. Huff Neo does not
accept `__ERROR` as a macro argument, so pass it on the stack, as in
`REQUIRE_WITH(x, __ERROR(PanicError))`.

## Proving the minimum number of SWAPs

The proof mode counts `SWAP` instructions emitted by BALLS for each macro. It executes each IR
computation once, follows the IR's dependency order and permits any legal legacy EVM `SWAP`, `DUP`
or `POP`. Calls to macros are atomic, using their IR stack effects. The result applies at the stated
stack depth and covers the emitted macro body before call expansion.

```sh
balls --prove-swaps --max-stack-depth 5 --proof-dir /tmp/balls-oracle tests/fixtures/min_swaps.balls
balls --verify-swap-proof /tmp/balls-oracle/EX tests/fixtures/min_swaps.balls
```

The default proof backend searches states with a 0–1 deque. It reports `optimal` when a replayed
witness matches a proved lower bound. `unproven` reports the available bounds when the search hits its
state limit. `infeasible` means the model admits no schedule at the requested depth. The default
limit is 100,000 distinct states per macro. Set `--proof-max-states` to change it. Pass
`--proof-seed DIR` to supply candidates at `DIR/MACRO/witness.steps`. Every supplied witness is
replayed before use.

With `--proof-dir`, each macro gets a fresh subdirectory. The bundle includes the IR binding, the
witness and, for an optimal oracle result, a closure certificate. Huff goes to stdout and proof
status to stderr. A search with no witness exits before emitting Huff.

This command reuses the one-swap witnesses above with a zero-state budget. It emits the witnesses
and reports `unproven` with bounds `0..=1` for each macro.

```sh
balls --prove-swaps --max-stack-depth 5 --proof-max-states 0 \
  --proof-seed /tmp/balls-oracle tests/fixtures/min_swaps.balls
```

### SAT backend

Put `cadical` and `drat-trim` on `PATH`. The optional backend uses the oracle or a supplied witness
to get an upper bound, then checks whether one fewer swap is possible. It keeps the final DIMACS
query and DRAT proof for positive certified costs. Zero swaps are certified by replay.

```sh
balls --prove-swaps --proof-backend sat --max-stack-depth 5 \
  --proof-seed /tmp/balls-oracle --proof-dir /tmp/balls-sat tests/fixtures/min_swaps.balls
balls --verify-swap-proof /tmp/balls-sat/EX tests/fixtures/min_swaps.balls
```

The verifier reconstructs the query from the source and checks the witness and proof. A resource
limit or tool failure leaves the result `unproven`. The integration suite uses CaDiCaL 2.1.3
(`f13d74439a5b5c963ac5b02d05ce93a8098018b8`) and drat-trim
(`2e3b2dc0ecf938addbd779d42877b6ed69d9a985`).

```sh
cargo test --locked --test exact_sat -- --ignored
cargo test --locked --test cli huff_neo_executes_min_swap_witnesses -- --ignored
```

### HuffSwap benchmark

Use a checkout of `eugenioclrc/huffswap-v2-core` at
`ccdd372d0a1f38a41e01c593255951f10a98660a` and Python 3 on Unix. The oracle run checks
`_CALC_AMOUNT_IN` at depth 4, then the 74 macros at depth 16. Both runs write per-macro logs,
witnesses and tab-separated results. Run the oracle first to collect seeds for SAT.
To include a two-phase scheduler for comparison, set `BALLS_HUFFSWAP_ANYTIME_BIN` to a local
executable that takes `SOURCE MACRO DEPTH` and prints `witness.steps` text to stdout.

```sh
export BALLS_HUFFSWAP_DIR=/path/to/huffswap-v2-core
export BALLS_HUFFSWAP_RESULTS=/tmp/balls-huffswap-proofs
cargo test --release --locked --test huffswap_exact huffswap_oracle_benchmark -- --ignored --nocapture
cargo test --release --locked --test huffswap_exact huffswap_sat_benchmark -- --ignored --nocapture
```

For EVM validation, splice the selected `macro.huff` bodies into a copy of HuffSwap and preserve
the handwritten regions. Rebuild the combined Huff using HuffSwap's templates. Assemble the pair
and mocks with `hnc -e paris`, update the embedded pair creation bytecode in the copy, and run
Foundry against it. Configure the test compiler calls to use `hnc` with the same EVM version.
The proof verifies the declared IR effects. Test the rebuilt contracts to check that the
declarations match the called Huff macros.

## Dependencies

BALLS is able to search for and create optimal stack schedules by going through and reordering
operations. To ensure that the code remains correct the system tracks "read" and "write"
dependencies. Some dependencies are quite straight forward to understand like `MEMORY` and
`STORAGE`. Having a "read" dependency means that you depend on it but that it does not matter in
what order it gets accessed so long as it does not get changed, "write" means that it affects the
dependency and that it's order has to remain fixed relative to other writes and to its preceding
e.g.

Original definition in code:
```
1. read A
2. write A
3. read A
4. read A
5. read A
6. write A
7. write A
```

Valid reordering:

```diff
1. read A
2. write A
+ 5. read A
+ 4. read A
+ 3. read A
6. write A
7. write A
```

**Invalid** reordering:

```diff
1. read A
- 3. read A
- 2. write A
4. read A
5. read A
- 7. write A
- 6. write A
```

The list of default dependencies, opcodes and their read/writes can be found under
[`src/transformer/std_evm.rs`](./src/transformer/std_evm.rs).


