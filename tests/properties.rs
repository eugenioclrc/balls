mod support;

use balls::parser::ast::Function;
use balls::parser::{lexer::lex, parser::parse_tokens};
use balls::transformer::analysis::{validate_and_get_symbols, Symbol, Symbols};
use support::program_gen::{build_case, Case};
use support::{choices, runner};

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
