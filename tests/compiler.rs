use balls::parser::{lexer::lex, parser::parse_tokens};
use balls::transformer::analysis::{validate_and_get_symbols, SemanticError, Symbol, Symbols};
use balls::transformer::ir_gen::{gen_ir, ValueSource};

fn symbols_for(source: &str) -> Result<Symbols, Vec<SemanticError>> {
    let tokens = lex(source).unwrap().into_iter().map(|t| t.inner).collect();
    let (nodes, errors) = parse_tokens(tokens);
    assert!(errors.is_empty(), "{errors:?}");
    validate_and_get_symbols(nodes.unwrap())
}

fn function<'a>(symbols: &'a Symbols, name: &str) -> &'a balls::parser::ast::Function {
    match &symbols[name].inner {
        Symbol::Function(function) => function,
        _ => panic!("expected function {name}"),
    }
}

#[test]
fn internal_call_preserves_memory_order() {
    let symbols = symbols_for(
        "fn READ_WORD() -> (out) { mstore(0x00, 0x2a) out = MIDDLE() }
         fn MIDDLE() -> (out) { out = INNER() }
         fn INNER() -> (out) { out = add(mload(0x00), 0x01) }",
    )
    .unwrap();

    assert!(function(&symbols, "MIDDLE")
        .reads
        .iter()
        .any(|dep| dep.inner == "MEMORY"));

    let (graph, sources, _) = gen_ir(function(&symbols, "READ_WORD"), &symbols);
    let mstore_id = sources
        .iter()
        .position(|source| matches!(source, ValueSource::Op(name) if name == "mstore"))
        .unwrap();
    let middle_id = sources
        .iter()
        .position(|source| matches!(source, ValueSource::MacroInvoke(name, _) if name == "MIDDLE"))
        .unwrap();
    assert!(graph.nodes[middle_id].post.contains(&mstore_id));
}

#[test]
fn internal_effects_merge_annotations_and_externs() {
    let symbols = symbols_for(
        "dependency EXTRA
         extern TOUCH() stack(0, 0) writes(MEMORY)
         extern INSPECT() stack(0, 0) reads(BALANCES)
         fn EFFECTS() reads(MEMORY, EXTRA) { TOUCH() INSPECT() TOUCH() }
         fn CALLER() -> (out) { EFFECTS() out = mload(0) }",
    )
    .unwrap();

    let effects = function(&symbols, "EFFECTS");
    assert_eq!(
        effects
            .reads
            .iter()
            .map(|d| d.inner.as_str())
            .collect::<Vec<_>>(),
        ["BALANCES", "EXTRA"]
    );
    assert_eq!(
        effects
            .writes
            .iter()
            .map(|d| d.inner.as_str())
            .collect::<Vec<_>>(),
        ["MEMORY"]
    );

    let (graph, sources, _) = gen_ir(function(&symbols, "CALLER"), &symbols);
    let effects_id = sources
        .iter()
        .position(|source| matches!(source, ValueSource::MacroInvoke(name, _) if name == "EFFECTS"))
        .unwrap();
    assert!(!graph.nodes[effects_id].post.contains(&effects_id));
    let mload_id = sources
        .iter()
        .position(|source| matches!(source, ValueSource::Op(name) if name == "mload"))
        .unwrap();
    assert!(graph.nodes[mload_id].post.contains(&effects_id));
}

#[test]
fn internal_effects_converge_for_cycles() {
    let symbols = symbols_for(
        "fn FIRST() { SECOND() }
         fn SECOND() { FIRST() mstore(0, 1) }",
    )
    .unwrap();

    for name in ["FIRST", "SECOND"] {
        let writes = &function(&symbols, name).writes;
        assert_eq!(
            writes.iter().map(|d| d.inner.as_str()).collect::<Vec<_>>(),
            ["MEMORY", "MEMSIZE"]
        );
    }
}

#[test]
fn rejects_calls_with_multiple_outputs() {
    for call in ["PAIR(1, 2)", "out = PAIR(1, 2)"] {
        let source = format!("fn PAIR(a, b) -> (a, b) {{}} fn CALLER() {{ {call} }}");
        let errors = symbols_for(&source).unwrap_err();
        let [SemanticError::UnsupportedCallOutputCount {
            ident,
            count: 2,
            span,
        }] = errors.as_slice()
        else {
            panic!("unexpected errors for {call}: {errors:?}");
        };
        assert_eq!(ident, "PAIR");
        let tokens = lex(&source).unwrap();
        let first = tokens[span.start].span.start;
        let end = tokens[span.end - 1].span.end;
        assert_eq!(&source[first..end], "PAIR(1, 2)");
    }
}

#[test]
fn accepts_supported_macro_arities() {
    let symbols = symbols_for(
        "fn PAIR(a, b) -> (a, b) {}
         fn TOUCH() { mstore(0, 1) }
         fn READ_WORD() -> (out) { out = mload(0) }
         fn CALLER() -> (out) { TOUCH() out = READ_WORD() }",
    )
    .unwrap();

    assert!(huff_for(&symbols, "PAIR").contains("returns(2)"));
    let caller = huff_for(&symbols, "CALLER");
    assert!(caller.contains("TOUCH()"));
    assert!(caller.contains("READ_WORD()"));

    let errors = symbols_for("fn TOUCH() {} fn CALLER() { out = TOUCH() }").unwrap_err();
    assert!(matches!(
        errors.as_slice(),
        [SemanticError::NoOutputFromCall(_, name, _)] if name == "TOUCH"
    ));
}

#[test]
fn blobhash_takes_blob_index() {
    let symbols = symbols_for("fn BLOB(idx) -> (hash) { hash = blobhash(idx) }").unwrap();
    assert!(huff_for(&symbols, "BLOB").contains("blobhash"));
}

fn huff_for(symbols: &Symbols, name: &str) -> String {
    use balls::huff_formatter::format_with_stack_comments;
    use balls::scheduling::{astar::AStarScheduler, schedulers::Dijkstra};

    let func = function(symbols, name);
    let (graph, sources, assignments) = gen_ir(func, symbols);
    let (steps, _) = Dijkstra.schedule(&graph, 1024);
    format_with_stack_comments(func, symbols, &graph, &sources, &assignments, steps, 32, 4)
}

#[test]
fn macro_arguments_resolve_constants_and_forward_local_parameters() {
    let symbols = symbols_for(
        "extern REQUIRE(err) stack(1, 0)
         fn CHECK(ok) { FORWARD<OVERFLOW_ERR>(ok) }
         fn FORWARD<OVERFLOW_ERR>(ok) { REQUIRE<OVERFLOW_ERR>(ok) }
         const OVERFLOW_ERR",
    )
    .unwrap();
    assert!(huff_for(&symbols, "CHECK").contains("FORWARD(OVERFLOW_ERR)"));
    assert!(huff_for(&symbols, "FORWARD").contains("REQUIRE(<OVERFLOW_ERR>)"));

    for name in ["ok", "UNKNOWN", "add"] {
        let source =
            format!("extern REQUIRE(err) stack(1, 0) fn BAD(ok) {{ REQUIRE<{name}>(ok) }}");
        assert!(matches!(
            symbols_for(&source).unwrap_err().as_slice(),
            [SemanticError::UndeclaredIdentifier(_, ident)] if ident.inner == name
        ));
    }
}

#[test]
fn function_selectors_stay_inside_macro_calls() {
    let symbols = symbols_for(
        r#"extern REQUIRE(err) stack(1, 0)
           fn CHECK(ok) {
               REQUIRE<__FUNC_SIG("Overflow()")>(ok)
               REQUIRE<__FUNC_SIG("Complex((uint256,address)[],bytes32)")>(ok)
               REQUIRE<__FUNC_SIG(deposit)>(ok)
           }"#,
    )
    .unwrap();
    let huff = huff_for(&symbols, "CHECK");
    for signature in [
        r#""Overflow()""#,
        r#""Complex((uint256,address)[],bytes32)""#,
        "deposit",
    ] {
        assert!(
            huff.contains(&format!("REQUIRE(__FUNC_SIG({signature}))")),
            "{huff}"
        );
    }
    assert!(!huff
        .lines()
        .any(|line| line.trim_start().starts_with("__FUNC_SIG(")));
}

#[test]
fn diff_preserves_operand_order() {
    let source = "fn DELTA(a, b) -> (out) { out = diff(b, a) }";
    let generated = huff_for(&symbols_for(source).unwrap(), "DELTA");
    let swap = generated
        .find("swap1")
        .expect("diff must swap its operands");
    let sub = generated.find("sub").unwrap();
    assert!(swap < sub);

    let plain_sub = symbols_for(&source.replace("diff", "sub")).unwrap();
    assert_eq!(generated, huff_for(&plain_sub, "DELTA"));
}

fn graph_for(source: &str, name: &str) -> balls::scheduling::ir::IRGraph {
    let symbols = symbols_for(source).unwrap();
    gen_ir(function(&symbols, name), &symbols).0
}

#[test]
fn schedule_enforces_endpoint_depth() {
    use balls::scheduling::astar::{AStarScheduler, ScheduleError};
    use balls::scheduling::schedulers::Dijkstra;

    for source in [
        "fn MACRO(a, b) -> (a, b) {}",
        "fn MACRO(a) -> (a, a) {}",
        "fn MACRO(a, b) -> (a) {}",
    ] {
        let graph = graph_for(source, "MACRO");
        assert_eq!(
            Dijkstra.try_schedule(&graph, 1).unwrap_err(),
            ScheduleError::EndpointTooDeep {
                required: 2,
                limit: 1,
            },
            "{source}"
        );
        Dijkstra.try_schedule(&graph, 2).unwrap();
    }
    let empty = graph_for("fn MACRO() {}", "MACRO");
    assert!(Dijkstra.try_schedule(&empty, 0).unwrap().0.is_empty());
}

#[test]
fn schedule_skips_unreachable_swap() {
    use balls::scheduling::{astar::AStarScheduler, schedulers::Guessooor, Step};

    let inputs = (0..18).map(|i| format!("a{i}")).collect::<Vec<_>>();
    let source = format!(
        "extern DISCARD() stack(17, 0) fn WIDE({}) {{ DISCARD({}) }}",
        inputs.join(", "),
        inputs[..17].join(", ")
    );
    let symbols = symbols_for(&source).unwrap();
    let (graph, sources, _) = gen_ir(function(&symbols, "WIDE"), &symbols);
    let discard_id = sources
        .iter()
        .position(|source| matches!(source, ValueSource::MacroInvoke(name, _) if name == "DISCARD"))
        .unwrap();

    let (steps, _) = Guessooor::new(0.035).try_schedule(&graph, 1024).unwrap();
    assert_eq!(steps, [Step::Comp(discard_id, false), Step::Pop]);
}

#[test]
fn schedule_reports_unreachable_start() {
    use balls::scheduling::astar::{AStarScheduler, ScheduleError};
    use balls::scheduling::schedulers::Dijkstra;

    let mut outputs = (0..18).map(|i| format!("a{i}")).collect::<Vec<_>>();
    let inputs = outputs.join(", ");
    outputs.swap(0, 17);
    let source = format!("fn MACRO({inputs}) -> ({}) {{}}", outputs.join(", "));
    let graph = graph_for(&source, "MACRO");
    assert_eq!(
        Dijkstra.try_schedule(&graph, 1024).unwrap_err(),
        ScheduleError::NoSchedule { limit: 1024 }
    );
}

#[test]
fn schedule_bounds_intermediate_states() {
    use balls::scheduling::astar::{AStarScheduler, ScheduleError};
    use balls::scheduling::schedulers::Dijkstra;

    let graph = graph_for("fn MACRO() -> (out) { out = add(1, 2) }", "MACRO");
    assert_eq!(
        Dijkstra.try_schedule(&graph, 1).unwrap_err(),
        ScheduleError::NoSchedule { limit: 1 }
    );
    Dijkstra.try_schedule(&graph, 2).unwrap();
}

#[test]
fn dijkstra_finds_minimum_swaps_for_permit() {
    use balls::scheduling::{astar::AStarScheduler, schedulers::Dijkstra, Step};

    let graph = graph_for(include_str!("../examples/permit_ma.balls"), "PERMIT");
    let (steps, _) = Dijkstra.schedule(&graph, 10);
    let swaps = steps
        .iter()
        .filter(|step| matches!(step, Step::Swap(_)))
        .count();
    assert_eq!(swaps, 2);
    assert_eq!(
        balls::scheduling::exact::verify_swap_witness(&graph, 10, &steps),
        Ok(2)
    );
}

#[test]
fn parallel_batches_stitch_a_legal_schedule() {
    use balls::scheduling::exact::verify_swap_witness;
    use balls::scheduling::{astar::AStarScheduler, schedulers::Dijkstra};

    // One cost layer takes over 4,096 expansions, so its batches are wide enough to run in parallel.
    let graph = graph_for("fn F(a, b, c, d, e, f, g, h, i, j) -> (a, c, b) {}", "F");
    let (steps, _) = Dijkstra.schedule(&graph, 1024);
    assert_eq!(verify_swap_witness(&graph, 1024, &steps), Ok(3));
}

#[test]
fn default_scheduler_finds_minimum_swaps_for_permit() {
    use balls::scheduling::exact::verify_swap_witness;
    use balls::scheduling::{astar::AStarScheduler, schedulers::Guessooor};

    let graph = graph_for(include_str!("../examples/permit_ma.balls"), "PERMIT");
    let guess = || Guessooor::new(0.035);
    let (steps, _) = guess().schedule(&graph, 1024);
    assert_eq!(verify_swap_witness(&graph, 1024, &steps), Ok(2));
    // The heuristic alone needs one more, so the default comes from the exact search.
    let (steps, _) = guess().search(&graph, 1024).unwrap();
    assert_eq!(verify_swap_witness(&graph, 1024, &steps), Ok(3));
}

#[test]
fn schedulers_settle_finished_inputs_before_the_end() {
    use balls::scheduling::exact::verify_swap_witness;
    use balls::scheduling::{astar::AStarScheduler, schedulers::Dijkstra};

    let source = include_str!("fixtures/min_swaps.balls");
    for name in ["EX", "KEEP_MIDDLE"] {
        let graph = graph_for(source, name);
        let (steps, _) = Dijkstra.schedule(&graph, 1024);
        assert_eq!(verify_swap_witness(&graph, 1024, &steps), Ok(1), "{name}");
    }
}

#[test]
fn comments_and_blank_sources_lex() {
    for (source, tokens) in [
        ("fn A() {} // c", 6),
        ("fn A() {} // c\r\n", 6),
        ("fn A() {} /* c */", 6),
        ("/* a */ // b\nfn A() {}", 6),
        ("// c", 0),
        ("// c\n", 0),
        ("/* c */", 0),
        ("  \n\t\n", 0),
        ("", 0),
    ] {
        let lexed = lex(source).unwrap_or_else(|err| panic!("{source:?}: {err:?}"));
        assert_eq!(lexed.len(), tokens, "{source:?}");
    }
    assert!(lex("fn A() {} /* c").is_err());
}

#[test]
fn guessooor_accepts_any_guess_factor() {
    use balls::scheduling::schedulers::Guessooor;
    use balls::scheduling::{astar::AStarScheduler, exact::verify_swap_witness};

    let graph = graph_for(
        "fn MACRO(a, b, c) -> (x) { x = add(sub(a, b), mul(c, a)) }",
        "MACRO",
    );
    for factor in [f32::INFINITY, 1e30, f32::NAN, -5.0, 0.0] {
        // `try_schedule` would answer with the exact search and never use the factor.
        let (steps, _) = Guessooor::new(factor)
            .search(&graph, 1024)
            .unwrap_or_else(|err| panic!("{factor}: {err}"));
        assert!(
            verify_swap_witness(&graph, 1024, &steps).is_ok(),
            "{factor}: {steps:?}"
        );
    }
}

fn effect_order(source: &str) -> Vec<(&'static str, Vec<String>)> {
    use balls::scheduling::astar::AStarScheduler;
    use balls::scheduling::schedulers::{Dijkstra, Guessooor};
    use balls::scheduling::Step;

    let symbols = symbols_for(source).unwrap();
    let (graph, sources, _) = gen_ir(function(&symbols, "MACRO"), &symbols);
    let named = |steps: Vec<Step>| {
        steps
            .into_iter()
            .filter_map(|step| match step {
                Step::Comp(id, _) => match &sources[id] {
                    ValueSource::Op(name) => Some(name.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    };
    vec![
        ("Dijkstra", named(Dijkstra.schedule(&graph, 1024).0)),
        (
            "Guessooor",
            named(Guessooor::new(0.035).schedule(&graph, 1024).0),
        ),
    ]
}

#[test]
fn state_writes_keep_their_order_around_jumps() {
    for (source, first, second) in [
        (
            "fn MACRO(dest) { mstore(0, 1) jump(dest) }",
            "mstore",
            "jump",
        ),
        (
            "fn MACRO(dest, c, v) { mstore(0, v) jumpi(dest, c) }",
            "mstore",
            "jumpi",
        ),
        (
            "fn MACRO(dest, c) { jumpi(dest, c) mstore(0, 1) }",
            "jumpi",
            "mstore",
        ),
        (
            "fn MACRO(dest, c) { mstore8(0, c) jump(dest) }",
            "mstore8",
            "jump",
        ),
        (
            "fn MACRO(dest) { calldatacopy(0, 0, 32) jump(dest) }",
            "calldatacopy",
            "jump",
        ),
        (
            "fn MACRO(dest, g, a) -> (s) { s = staticcall(g, a, 0, 0, 0, 32) jump(dest) }",
            "staticcall",
            "jump",
        ),
    ] {
        for (scheduler, ops) in effect_order(source) {
            let position = |op| ops.iter().position(|name| name == op).unwrap();
            assert!(
                position(first) < position(second),
                "{scheduler}: {source}: {ops:?}"
            );
        }
    }
}

#[test]
fn fixed_programs_replay_on_the_forward_model() {
    use balls::scheduling::exact::verify_swap_witness;
    use balls::scheduling::schedulers::{Dijkstra, Guessooor};
    use balls::scheduling::{astar::AStarScheduler, Step};

    fn check(scheduler: impl AStarScheduler, graph: &balls::scheduling::ir::IRGraph, label: &str) {
        let (steps, _) = scheduler.try_schedule(graph, 1024).unwrap();
        let swaps = steps.iter().filter(|s| matches!(s, Step::Swap(_))).count() as u32;
        assert_eq!(
            verify_swap_witness(graph, 1024, &steps),
            Ok(swaps),
            "{label}: {steps:?}"
        );
    }

    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    for entry in std::fs::read_dir(examples).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "balls") {
            continue;
        }
        let symbols = symbols_for(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for (name, symbol) in &symbols {
            if let Symbol::Function(func) = &symbol.inner {
                let graph = gen_ir(func, &symbols).0;
                check(
                    Guessooor::new(0.035),
                    &graph,
                    &format!("{}:{name}", path.display()),
                );
            }
        }
    }

    let copies = vec!["a"; 18].join(", ");
    for source in [
        format!("fn MACRO(a) -> ({copies}) {{}}"),
        "fn MACRO(_, _, c) -> (_) {}".into(),
        "fn MACRO() -> (x) { x = 1 x = 2 }".into(),
        "fn MACRO<z>() -> (x, y, w) { x = z y = x w = z }".into(),
        "fn MACRO(a, b) -> (x) { x = lt(b, a) }".into(),
        "fn MACRO(a, b, n) -> (x) { x = addmod(b, a, n) }".into(),
        "fn MACRO() -> (a, b) { a = sload(0) sstore(0, 1) b = sload(0) }".into(),
    ] {
        let graph = graph_for(&source, "MACRO");
        check(Guessooor::new(0.035), &graph, &source);
        check(Dijkstra, &graph, &source);
    }
}
