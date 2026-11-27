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
         fn CALLER() { EFFECTS() }",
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
