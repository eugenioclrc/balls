mod support;

use std::cell::Cell;
use std::time::{Duration, Instant};

use balls::huff_formatter::format_with_stack_comments;
use balls::parser::ast::Function;
use balls::parser::{lexer::lex, parser::parse_tokens};
use balls::scheduling::astar::AStarScheduler;
use balls::scheduling::exact::{prove_min_swaps, verify_swap_witness, ProofStatus};
use balls::scheduling::schedulers::{Dijkstra, Guessooor};
use balls::scheduling::Step;
use balls::transformer::analysis::{validate_and_get_symbols, Symbol, Symbols};
use balls::transformer::ir_gen::gen_ir;
use num_bigint::BigUint;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use support::program_gen::{build_case, Case, PRELUDE_BALLS, PRELUDE_FUNCTIONS, PRELUDE_HUFF};
use support::{choices, run_balls, runner, scratch_path};

fn symbols_for(source: &str) -> Symbols {
    let tokens = lex(source)
        .unwrap_or_else(|err| panic!("{err:?}\n{source}"))
        .into_iter()
        .map(|t| t.inner)
        .collect();
    let (nodes, errors) = parse_tokens(tokens);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    validate_and_get_symbols(nodes.unwrap()).unwrap_or_else(|err| panic!("{err:?}\n{source}"))
}

fn function<'a>(symbols: &'a Symbols, name: &str) -> &'a Function {
    match &symbols[name].inner {
        Symbol::Function(function) => function,
        other => panic!("expected function {name}, got {other:?}"),
    }
}

fn check_case_is_valid(case: &Case) {
    let symbols = symbols_for(&case.source);
    let func = function(&symbols, &case.name);
    assert_eq!(func.inputs.len(), case.inputs.len(), "{}", case.source);
    assert_eq!(func.outputs.len(), case.outputs.len(), "{}", case.source);
}

#[test]
fn generated_cases_are_valid_balls() {
    let empty = build_case("P", &[]);
    check_case_is_valid(&empty);
    assert!(empty.inputs.is_empty() && empty.outputs.is_empty());
    assert!(empty.source.ends_with("fn P() {\n}\n"), "{}", empty.source);

    runner(256)
        .run(&choices(), |bytes| {
            check_case_is_valid(&build_case("P", &bytes));
            Ok(())
        })
        .unwrap();
}

const DEPTH: usize = 8;
const ORACLE_STATES: usize = 5_000;
/// Per-case time limit from `BALLS_FUZZ_SLOW_SECS`, off by default. A wall-clock limit fails on
/// a loaded machine, so the default suite only reports cases slower than [`REPORT_SLOW`].
fn slow_case() -> Option<Duration> {
    let value = std::env::var("BALLS_FUZZ_SLOW_SECS").ok()?;
    let secs = value
        .parse()
        .unwrap_or_else(|_| panic!("BALLS_FUZZ_SLOW_SECS must be a number, got {value:?}"));
    Some(Duration::from_secs(secs))
}

const REPORT_SLOW: Duration = Duration::from_secs(1);

fn swaps(steps: &[Step]) -> u32 {
    steps
        .iter()
        .filter(|step| matches!(step, Step::Swap(_)))
        .count() as u32
}

#[test]
fn long_generated_cases_often_return_values() {
    let (mut long, mut with_outputs) = (0, 0);
    let mut runner = runner(512);
    let strategy = choices();
    for _ in 0..512 {
        let bytes = strategy.new_tree(&mut runner).unwrap().current();
        let case = build_case("P", &bytes);
        let body = case.source.rsplit("fn P(").next().unwrap();
        if body.lines().count() >= 5 {
            long += 1;
            with_outputs += usize::from(!case.outputs.is_empty());
        }
    }
    assert!(long > 0);
    assert!(
        with_outputs * 2 >= long,
        "{with_outputs} of {long} cases with 3+ statements return values"
    );
}

#[test]
fn slow_case_limit_is_opt_in() {
    if std::env::var_os("BALLS_FUZZ_SLOW_SECS").is_none() {
        assert_eq!(slow_case(), None);
    }
}

#[test]
fn schedules_replay_on_the_forward_model() {
    let scheduled = Cell::new(0u32);
    let with_swaps = Cell::new(0u32);
    let cases = Cell::new(0u32);
    let slow_limit = slow_case();
    runner(256)
        .run(&choices(), |bytes| {
            let start = Instant::now();
            let case = build_case("P", &bytes);
            let source = &case.source;
            let symbols = symbols_for(source);
            let func = function(&symbols, "P");
            let (graph, sources, assignments) = gen_ir(func, &symbols);
            // The heuristic alone: `try_schedule` would run Dijkstra's search first.
            let guess = Guessooor::new(0.035).search(&graph, DEPTH);
            let dijkstra = Dijkstra.try_schedule(&graph, DEPTH);
            prop_assert!(
                guess.is_ok() == dijkstra.is_ok(),
                "Guessooor {:?} vs Dijkstra {:?}\n{source}",
                guess.as_ref().err(),
                dijkstra.as_ref().err()
            );
            for (name, result) in [("Guessooor", &guess), ("Dijkstra", &dijkstra)] {
                if let Ok((steps, _)) = result {
                    let replayed = verify_swap_witness(&graph, DEPTH, steps);
                    prop_assert!(
                        replayed == Ok(swaps(steps)),
                        "{name}: {replayed:?} for {steps:?}\n{source}"
                    );
                    let huff = format_with_stack_comments(
                        func,
                        &symbols,
                        &graph,
                        &sources,
                        &assignments,
                        steps.clone(),
                        32,
                        4,
                    );
                    prop_assert!(huff.contains("#define macro P("), "{name}: {huff}");
                }
            }
            cases.set(cases.get() + 1);
            if let (Ok((guess, _)), Ok((dijkstra, _))) = (&guess, &dijkstra) {
                let best = swaps(dijkstra);
                prop_assert!(
                    best <= swaps(guess),
                    "Dijkstra {best} > Guessooor {}\n{source}",
                    swaps(guess)
                );
                let search = prove_min_swaps(&graph, DEPTH, ORACLE_STATES, None).unwrap();
                prop_assert!(
                    search.lower_bound <= best,
                    "oracle lower bound {} > Dijkstra {best}\n{source}",
                    search.lower_bound
                );
                prop_assert!(
                    search.status != ProofStatus::Infeasible,
                    "oracle infeasible, Dijkstra found {dijkstra:?}\n{source}"
                );
                if search.status == ProofStatus::Optimal {
                    prop_assert!(search.upper_bound.unwrap() <= best, "{search:?}\n{source}");
                }
                scheduled.set(scheduled.get() + 1);
                with_swaps.set(with_swaps.get() + u32::from(best > 0));
            }
            let elapsed = start.elapsed();
            if let Some(limit) = slow_limit {
                prop_assert!(elapsed < limit, "took {elapsed:?}\n{source}");
            }
            if elapsed > REPORT_SLOW {
                eprintln!("slow case ({elapsed:?}):\n{source}");
            }
            Ok(())
        })
        .unwrap();
    eprintln!(
        "{} cases, {} scheduled, {} with swaps",
        cases.get(),
        scheduled.get(),
        with_swaps.get()
    );
    assert!(scheduled.get() * 2 >= cases.get(), "too few schedules");
    assert!(with_swaps.get() > 0, "no case needed a swap");
}

const FRAGMENTS: [&str; 42] = [
    "fn",
    "extern",
    "const",
    "dependency",
    "stack",
    "reads",
    "writes",
    "->",
    "(",
    ")",
    "{",
    "}",
    "<",
    ">",
    "[",
    "]",
    ",",
    "=",
    "A",
    "B",
    "x",
    "y",
    "_",
    "x'",
    "add",
    "sub",
    "sstore",
    "sload",
    "mstore",
    "caller",
    "__ERROR",
    "MEMORY",
    "0",
    "1",
    "0x",
    "0x1f",
    "99999999999999999999",
    "// c\n",
    "/* c */",
    "\n",
    "é",
    "fn A(x) -> (x) {}",
];

#[test]
fn cli_never_panics_on_token_soup() {
    let soup = prop::collection::vec(prop::sample::select(&FRAGMENTS[..]), 0..40);
    runner(128)
        .run(&soup, |fragments| {
            let source = fragments.join(" ");
            let output = run_balls(
                &source,
                &["--max-stack-depth", "6"],
                Duration::from_secs(20),
            );
            prop_assert!(output.is_some(), "no result within 20 s\n{source}");
            let output = output.unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            prop_assert!(
                matches!(output.status.code(), Some(0 | 1)),
                "{:?}: {stderr}\n{source}",
                output.status
            );
            prop_assert!(!stderr.contains("panicked"), "{stderr}\n{source}");
            if output.status.code() == Some(1) {
                prop_assert!(output.stdout.is_empty(), "{output:?}\n{source}");
            }
            Ok(())
        })
        .unwrap();
}

const TARGETS: [&str; 9] = ["", "x", "y", "w", "_", "q", "C", "add", "M"];
const CALLEES: [&str; 17] = [
    "add", "sub", "iszero", "sload", "mstore", "jump", "M<q>", "M<0x1>", "M", "A", "B<q>", "B",
    "__ERROR", "caller", "msize", "C", "nope",
];
const ATOMS: [&str; 11] = [
    "x",
    "y",
    "w",
    "_",
    "q",
    "C",
    "0x1",
    "caller()",
    "__ERROR(Boom)",
    "M<q>(x)",
    "add(x, y)",
];

fn statement_strategy() -> impl Strategy<Value = String> {
    (
        prop::sample::select(&TARGETS[..]),
        prop::sample::select(&CALLEES[..]),
        prop::collection::vec(prop::sample::select(&ATOMS[..]), 0..4),
    )
        .prop_map(|(target, callee, args)| {
            let call = format!("{callee}({})", args.join(", "));
            if target.is_empty() {
                call
            } else {
                format!("{target} = {call}")
            }
        })
}

/// Well-formed statements with random names and arities, so most cases reach validation, IR
/// generation and the schedulers instead of stopping at the parser.
#[test]
fn cli_never_panics_on_function_soup() {
    let names = prop::sample::subsequence(vec!["x", "y", "w", "_"], 0..=4);
    let body = prop::collection::vec(statement_strategy(), 0..6);
    let strategy = (names.clone(), names, body, any::<bool>());
    runner(256)
        .run(&strategy, |(inputs, outputs, body, dijkstra)| {
            let source = format!(
                "extern M(z) stack(1, 1) reads(MEMORY)\nconst C\n\
                 fn B<q>(x) -> (x) {{}}\nfn A<q>({}) -> ({}) {{\n    {}\n}}\n",
                inputs.join(", "),
                outputs.join(", "),
                body.join("\n    ")
            );
            let mut args = vec!["--max-stack-depth", "6"];
            if dijkstra {
                args.push("--dijkstra");
            }
            let output = run_balls(&source, &args, Duration::from_secs(20));
            prop_assert!(output.is_some(), "no result within 20 s\n{source}");
            let output = output.unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            prop_assert!(
                matches!(output.status.code(), Some(0 | 1)),
                "{:?}: {stderr}\n{source}",
                output.status
            );
            prop_assert!(!stderr.contains("panicked"), "{stderr}\n{source}");
            if output.status.code() == Some(1) {
                prop_assert!(output.stdout.is_empty(), "{output:?}\n{source}");
            }
            Ok(())
        })
        .unwrap();
}

fn huff_word(value: &BigUint) -> String {
    format!("0x{value:x}")
}

fn check_line(push: &str, expected: &BigUint, label: &str) -> String {
    format!(
        "    {push} {} eq {label} jumpi 0x00 0x00 revert {label}:\n",
        huff_word(expected)
    )
}

fn evm_test(case: &Case) -> String {
    let mut test = format!(
        "#define test TEST_{}() = takes(0) returns(0) {{\n    0xdeadbeef\n",
        case.name
    );
    for input in case.inputs.iter().rev() {
        test.push_str(&format!("    {}\n", huff_word(input)));
    }
    test.push_str(&format!("    {}()\n", case.name));
    for (j, output) in case.outputs.iter().enumerate() {
        test.push_str(&check_line("", output, &format!("o{j}")));
    }
    test.push_str(&check_line("", &BigUint::from(0xdeadbeefu32), "sent"));
    test.push_str(&check_line("msize", &case.msize, "ms"));
    for k in 0..3 {
        test.push_str(&check_line(
            &format!("0x0{k} sload"),
            &case.storage[k],
            &format!("s{k}"),
        ));
        test.push_str(&check_line(
            &format!("0x0{k} tload"),
            &case.transient[k],
            &format!("t{k}"),
        ));
    }
    for (p, offset) in [0x00, 0x20, 0x40].iter().enumerate() {
        let push = format!("0x{offset:02x} mload");
        test.push_str(&check_line(&push, &case.memory[p], &format!("m{offset}")));
    }
    test.push_str("    stop\n}\n");
    test
}

/// Formats `name` from `source` with one scheduler, or `None` without a schedule at [`DEPTH`].
fn compile_macro(source: &str, name: &str, dijkstra: bool) -> Option<String> {
    let symbols = symbols_for(source);
    let func = function(&symbols, name);
    let (graph, sources, assignments) = gen_ir(func, &symbols);
    let schedule = if dijkstra {
        Dijkstra.try_schedule(&graph, DEPTH)
    } else {
        Guessooor::new(0.035).try_schedule(&graph, DEPTH)
    };
    let (steps, _) = schedule.ok()?;
    Some(format_with_stack_comments(
        func,
        &symbols,
        &graph,
        &sources,
        &assignments,
        steps,
        32,
        4,
    ))
}

/// Runs Huff Neo's test runner on `huff` and returns each test's name and whether it passed.
fn run_hnc(huff: &str) -> Vec<(String, bool)> {
    let path = scratch_path("evm.huff");
    std::fs::write(&path, huff).unwrap();
    let output = std::process::Command::new("hnc")
        .current_dir(path.parent().unwrap())
        .arg(&path)
        .args(["test", "--no-proxy", "--format", "json"])
        .output()
        .expect("failed to run Huff Neo (hnc)");
    let _ = std::fs::remove_file(&path);
    let report = String::from_utf8_lossy(&output.stdout);
    let results: Vec<(String, bool)> = report
        .split("\"name\": \"")
        .skip(1)
        .map(|entry| {
            let name = entry.split('"').next().unwrap().trim_start_matches("TEST_");
            (name.to_string(), entry.contains("\"passed\": true"))
        })
        .collect();
    assert!(
        !results.is_empty(),
        "no Huff Neo report: {report}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    results
}

/// Compiles every case with one scheduler and checks it in Huff Neo against its reference values.
/// Cases without a schedule at [`DEPTH`] are skipped.
fn evm_results(cases: &[Case], dijkstra: bool) -> Vec<(String, bool)> {
    let prelude: String = PRELUDE_FUNCTIONS
        .iter()
        .map(|name| compile_macro(PRELUDE_BALLS, name, dijkstra).unwrap() + "\n\n")
        .collect();
    let compiled: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let huff = compile_macro(&case.source, &case.name, dijkstra)?;
            Some(format!("{huff}\n\n{}", evm_test(case)))
        })
        .collect();
    compiled
        .chunks(25)
        .flat_map(|batch| run_hnc(&format!("{PRELUDE_HUFF}\n{prelude}{}", batch.join("\n"))))
        .collect()
}

fn hand_written_case(expected: u64) -> Case {
    let zero = || [BigUint::from(0u8), BigUint::from(0u8), BigUint::from(0u8)];
    Case {
        name: "P0".into(),
        source: format!("{PRELUDE_BALLS}fn P0(a1) -> (v1) {{ v1 = add(a1, 0x01) }}\n"),
        inputs: vec![BigUint::from(2u8)],
        outputs: vec![BigUint::from(expected)],
        storage: zero(),
        transient: zero(),
        memory: zero(),
        msize: BigUint::from(0u8),
    }
}

#[test]
#[ignore = "requires Huff Neo (hnc)"]
fn evm_harness_detects_a_wrong_expectation() {
    assert_eq!(
        evm_results(&[hand_written_case(3)], false),
        [("P0".to_string(), true)]
    );
    assert_eq!(
        evm_results(&[hand_written_case(4)], false),
        [("P0".to_string(), false)]
    );
}

#[test]
#[ignore = "requires Huff Neo (hnc)"]
fn evm_matches_reference() {
    let mut runner = runner(200);
    let strategy = choices();
    let count = runner.config().cases as usize;
    let cases: Vec<Case> = (0..count)
        .map(|i| {
            let bytes = strategy.new_tree(&mut runner).unwrap().current();
            build_case(&format!("P{i}"), &bytes)
        })
        .collect();
    for dijkstra in [false, true] {
        let results = evm_results(&cases, dijkstra);
        let failed: Vec<&str> = results
            .iter()
            .filter(|(_, passed)| !passed)
            .map(|(name, _)| {
                let case = cases.iter().find(|case| case.name == *name).unwrap();
                case.source.strip_prefix(PRELUDE_BALLS).unwrap()
            })
            .collect();
        assert!(
            failed.is_empty(),
            "dijkstra={dijkstra}: {} of {} failed\n{}",
            failed.len(),
            results.len(),
            failed.join("\n")
        );
        assert!(
            results.len() * 2 >= cases.len(),
            "dijkstra={dijkstra}: only {} of {} cases ran",
            results.len(),
            cases.len()
        );
        eprintln!("dijkstra={dijkstra}: {} cases passed", results.len());
    }
}
