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
use proptest::prelude::*;
use support::program_gen::{build_case, Case};
use support::{choices, run_balls, runner};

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
const SLOW_CASE: Duration = Duration::from_secs(5);

fn swaps(steps: &[Step]) -> u32 {
    steps
        .iter()
        .filter(|step| matches!(step, Step::Swap(_)))
        .count() as u32
}

#[test]
fn schedules_replay_on_the_forward_model() {
    let scheduled = Cell::new(0u32);
    let with_swaps = Cell::new(0u32);
    let cases = Cell::new(0u32);
    runner(256)
        .run(&choices(), |bytes| {
            let start = Instant::now();
            let case = build_case("P", &bytes);
            let source = &case.source;
            let symbols = symbols_for(source);
            let func = function(&symbols, "P");
            let (graph, sources, assignments) = gen_ir(func, &symbols);
            let guess = Guessooor::new(0.035).try_schedule(&graph, DEPTH);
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
            prop_assert!(elapsed < SLOW_CASE, "took {elapsed:?}\n{source}");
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
