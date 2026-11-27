use balls::parser::{lexer::lex, parser::parse_tokens};
use balls::scheduling::{
    exact::{
        certificate::{decode_witness, encode_witness},
        prove_min_swaps, prove_min_swaps_with_certificate, verify_oracle_certificate,
        verify_swap_witness, OracleCertificate, ProofStatus,
    },
    ir::IRGraph,
    Step,
};
use balls::transformer::{
    analysis::{validate_and_get_symbols, Symbol},
    ir_gen::gen_ir,
};

const STORE_THEN_SWAP: &str = "fn MACRO(a,b,c,d,e) -> (e,d,c) { mstore(a,b) }";
const KEEP_MIDDLE: &str = "fn MACRO(a,b,c) -> (b) {}";

fn graph_for(source: &str) -> IRGraph {
    let tokens = lex(source).unwrap().into_iter().map(|t| t.inner).collect();
    let (nodes, errors) = parse_tokens(tokens);
    assert!(errors.is_empty(), "{errors:?}");
    let symbols = validate_and_get_symbols(nodes.unwrap()).unwrap();
    let Symbol::Function(function) = &symbols["MACRO"].inner else {
        panic!("expected MACRO function");
    };
    gen_ir(function, &symbols).0
}

fn keep_middle_witness() -> Vec<Step> {
    vec![Step::Pop, Step::Dup(1), Step::Swap(2), Step::Pop, Step::Pop]
}

#[test]
fn replays_store_then_swap() {
    assert_eq!(
        verify_swap_witness(
            &graph_for(STORE_THEN_SWAP),
            5,
            &[Step::Comp(5, false), Step::Swap(2)]
        ),
        Ok(1)
    );
}

#[test]
fn replays_keep_middle() {
    let graph = graph_for(KEEP_MIDDLE);
    assert_eq!(
        verify_swap_witness(&graph, 3, &keep_middle_witness()),
        Ok(1)
    );
    assert!(verify_swap_witness(&graph, 2, &keep_middle_witness()).is_err());
}

#[test]
fn replays_variant_with_permuted_operands() {
    let graph = graph_for("fn MACRO(a,b) -> (out) { out = lt(b,a) }");
    assert_eq!(
        verify_swap_witness(&graph, 2, &[Step::Comp(2, true)]),
        Ok(0)
    );
    assert!(verify_swap_witness(&graph, 2, &[Step::Comp(2, false)]).is_err());
}

#[test]
fn rejects_illegal_steps() {
    let graph = graph_for("fn MACRO(a,b) -> (out) { out = sub(b,a) }");
    assert!(verify_swap_witness(&graph, 2, &[Step::Comp(2, false)]).is_err());
    assert!(verify_swap_witness(&graph, 2, &[Step::Comp(2, true)]).is_err());

    let graph = graph_for("fn MACRO(a,b) { mstore(a,b) mstore(a,b) }");
    assert!(verify_swap_witness(&graph, 2, &[Step::Comp(3, false)]).is_err());

    let graph = graph_for("extern TOUCH() stack(0, 0) fn MACRO() { TOUCH() }");
    assert_eq!(
        verify_swap_witness(&graph, 0, &[Step::Comp(0, false)]),
        Ok(0)
    );
    assert!(verify_swap_witness(&graph, 0, &[]).is_err());
    assert!(verify_swap_witness(&graph, 0, &[Step::Comp(0, false), Step::Comp(0, false)]).is_err());

    let graph = graph_for("fn MACRO(a,b) -> (b,a) {}");
    assert!(verify_swap_witness(&graph, 2, &[]).is_err());
    assert!(verify_swap_witness(&graph, 2, &[Step::Dup(1), Step::Pop, Step::Swap(1)]).is_err());
    assert!(verify_swap_witness(&graph, 2, &[Step::Dup(0)]).is_err());
    assert!(verify_swap_witness(&graph, 2, &[Step::Swap(0)]).is_err());
    assert!(verify_swap_witness(&graph, 2, &[Step::Comp(0, false)]).is_err());
}

#[test]
fn replays_evm_stack_depth_boundaries() {
    let inputs = (0..18).map(|index| format!("a{index}")).collect::<Vec<_>>();
    let first_sixteen = inputs[..16].join(",");
    let graph = graph_for(&format!(
        "fn MACRO({first_sixteen}) -> (a15,{first_sixteen}) {{}}"
    ));
    assert_eq!(verify_swap_witness(&graph, 17, &[Step::Dup(16)]), Ok(0));

    let mut output_order = inputs[..17].to_vec();
    output_order.swap(0, 16);
    let graph = graph_for(&format!(
        "fn MACRO({}) -> ({}) {{}}",
        inputs[..17].join(","),
        output_order.join(","),
    ));
    assert_eq!(verify_swap_witness(&graph, 17, &[Step::Swap(16)]), Ok(1));

    let all = inputs.join(",");
    let graph = graph_for(&format!("fn MACRO({all}) -> (a16,{all}) {{}}"));
    assert!(verify_swap_witness(&graph, 19, &[Step::Dup(17)]).is_err());
    let mut output_order = inputs;
    output_order.swap(0, 17);
    let graph = graph_for(&format!(
        "fn MACRO({all}) -> ({}) {{}}",
        output_order.join(",")
    ));
    assert!(verify_swap_witness(&graph, 18, &[Step::Swap(17)]).is_err());
}

#[test]
fn oracle_proves_one_swap() {
    for (source, depth) in [
        (STORE_THEN_SWAP, 5),
        (KEEP_MIDDLE, 3),
        ("fn MACRO(a,b) -> (b,a) {}", 2),
    ] {
        let graph = graph_for(source);
        let search = prove_min_swaps(&graph, depth, 100_000, None).unwrap();
        assert_eq!(search.status, ProofStatus::Optimal, "{source}");
        assert_eq!(search.lower_bound, 1);
        assert_eq!(search.upper_bound, Some(1));
        assert_eq!(
            verify_swap_witness(&graph, depth, search.witness.as_deref().unwrap()),
            Ok(1)
        );
        assert!(search.certificate.is_none());
    }
}

#[test]
fn oracle_handles_zero_and_depth_limit() {
    for (source, depth) in [
        ("fn MACRO() {}", 0),
        ("fn MACRO(a) -> (a,a) {}", 2),
        ("fn MACRO(a) { iszero(a) }", 1),
        (
            "extern TOUCH() stack(0, 0) writes(MEMORY) fn MACRO() { TOUCH() TOUCH() }",
            0,
        ),
    ] {
        let graph = graph_for(source);
        let search = prove_min_swaps(&graph, depth, 100, None).unwrap();
        assert_eq!(search.status, ProofStatus::Optimal, "{source}");
        assert_eq!(search.upper_bound, Some(0));
        assert_eq!(
            verify_swap_witness(&graph, depth, search.witness.as_deref().unwrap()),
            Ok(0)
        );
    }

    for source in [
        "fn MACRO(a,b) {}",
        "fn MACRO(a) -> (a,a) {}",
        "fn MACRO() -> (out) { out = add(1,2) }",
    ] {
        let search = prove_min_swaps(&graph_for(source), 1, 100, None).unwrap();
        assert_eq!(search.status, ProofStatus::Infeasible, "{source}");
        assert!(search.witness.is_none());
        assert!(search.upper_bound.is_none());
    }
}

#[test]
fn small_budget_keeps_valid_incumbent_unproven() {
    let graph = graph_for(KEEP_MIDDLE);
    let incumbent = keep_middle_witness();
    for cap in [0, 1] {
        let search = prove_min_swaps(&graph, 3, cap, Some(&incumbent)).unwrap();
        assert_eq!(search.status, ProofStatus::Unproven);
        assert_eq!(search.lower_bound, 0);
        assert_eq!(search.upper_bound, Some(1));
        assert_eq!(search.witness.as_deref(), Some(incumbent.as_slice()));
        assert_eq!(search.states, cap);
        assert!(search.certificate.is_none());
    }
    assert!(prove_min_swaps(&graph, 3, 0, Some(&[])).is_err());
}

#[test]
fn checks_optimality_certificate() {
    let graph = graph_for(KEEP_MIDDLE);
    let search = prove_min_swaps_with_certificate(&graph, 3, 100, None).unwrap();
    let witness = search.witness.as_deref().unwrap();
    let text = search.certificate.unwrap().to_text();
    let certificate = OracleCertificate::from_text(&text).unwrap();
    assert_eq!(certificate.to_text(), text);
    assert!(verify_oracle_certificate(&graph, 3, witness, &certificate).is_ok());
    assert!(verify_oracle_certificate(&graph, 4, witness, &certificate).is_err());
    assert!(
        verify_oracle_certificate(&graph, 3, &witness[..witness.len() - 1], &certificate).is_err()
    );

    let mut other_graph = graph.clone();
    other_graph.nodes[0].blocked_by = Some(100);
    assert!(verify_oracle_certificate(&other_graph, 3, witness, &certificate).is_err());

    let required = "state 0 111 0 1\n";
    assert!(text.contains(required));
    let missing = text.replace(required, "");
    let goal = format!("{text}state 0 111 1\n");
    let invalid_id = format!("{text}state 0 111 3\n");
    let invalid_dimension = format!("{text}state 0 11 2\n");
    let invalid_cost = format!("{text}state 1 111 2\n");
    let duplicate = format!("{text}{required}");
    for tampered in [
        missing,
        goal,
        invalid_id,
        invalid_dimension,
        invalid_cost,
        duplicate,
    ] {
        assert!(
            OracleCertificate::from_text(&tampered)
                .and_then(|certificate| verify_oracle_certificate(&graph, 3, witness, &certificate))
                .is_err(),
            "{tampered}"
        );
    }
}

#[test]
fn certificate_checks_positive_cost_edges_and_labels() {
    let graph = graph_for("fn MACRO(a,b,c) -> (b,c,a) {}");
    let incumbent = [Step::Swap(1), Step::Swap(1), Step::Swap(2), Step::Swap(1)];
    assert_eq!(verify_swap_witness(&graph, 3, &incumbent), Ok(4));
    let search = prove_min_swaps_with_certificate(&graph, 3, 100, Some(&incumbent)).unwrap();
    assert_eq!(search.status, ProofStatus::Optimal);
    assert_eq!(search.lower_bound, 2);
    assert_eq!(search.upper_bound, Some(2));
    let witness = search.witness.as_deref().unwrap();
    let certificate = search.certificate.unwrap();
    assert!(verify_oracle_certificate(&graph, 3, witness, &certificate).is_ok());

    let text = certificate.to_text();
    let after_swap = "state 1 111 0 2 1\n";
    let after_pop = "state 0 111 0 1\n";
    assert!(text.contains(after_swap));
    assert!(text.contains(after_pop));
    for tampered in [
        text.replace(after_swap, ""),
        text.replace(after_pop, "state 1 111 0 1\n"),
    ] {
        let certificate = OracleCertificate::from_text(&tampered).unwrap();
        assert!(verify_oracle_certificate(&graph, 3, witness, &certificate).is_err());
    }
}

#[test]
fn certificate_accepts_zero_cost_with_replay() {
    let graph = graph_for("fn MACRO(a) -> (a,a) {}");
    let search = prove_min_swaps_with_certificate(&graph, 2, 0, Some(&[Step::Dup(1)])).unwrap();
    let certificate = search.certificate.unwrap();
    assert_eq!(search.status, ProofStatus::Optimal);
    assert!(verify_oracle_certificate(&graph, 2, &[Step::Dup(1)], &certificate).is_ok());
    assert!(verify_oracle_certificate(&graph, 2, &[], &certificate).is_err());
}

#[test]
fn witness_encoding_round_trips_every_step() {
    let steps = [
        Step::Comp(3, true),
        Step::Comp(2, false),
        Step::Swap(1),
        Step::Dup(1),
        Step::Pop,
    ];
    let text = "comp 3 1\ncomp 2 0\nswap 1\ndup 1\npop\n";
    assert_eq!(encode_witness(&steps), text);
    assert_eq!(decode_witness(text).unwrap(), steps);
    for invalid in [
        "comp 0 true",
        "comp 2 0 trailing",
        "swap",
        "dup -1",
        "pop 1",
        "nop",
    ] {
        assert!(decode_witness(invalid).is_err(), "{invalid}");
    }
}
