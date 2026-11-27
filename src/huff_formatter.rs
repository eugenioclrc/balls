use crate::parser::ast::{Function, MacroArg};
use crate::scheduling::ir::{CompNodeId, IRGraph};
use crate::scheduling::Step;
use crate::transformer::analysis::Symbols;
use crate::transformer::ir_gen::ValueSource;

/// Minimum character width for the comment start such that at least the ending "// returns: [..."
/// is nicely formatted.
const MIN_EXTRA_SIZE: usize = 12;
const COMMENT_PREFIX_LEN: usize = "// ".len();
const MAX_FORMAT_WIDTH: usize = u16::MAX as usize;

pub fn validate_format_params(comment_start: usize, indent: usize) -> Option<String> {
    let Some(min_comment_start) = indent.checked_add(MIN_EXTRA_SIZE) else {
        return Some(format!("Specified indent ({indent}) is too large"));
    };
    if comment_start < min_comment_start {
        return Some(format!(
            "Specified comment start ({}) below minimum ({})",
            comment_start, min_comment_start
        ));
    }

    let max_comment_start =
        MAX_FORMAT_WIDTH.min(indent.saturating_add(MAX_FORMAT_WIDTH - COMMENT_PREFIX_LEN));
    (comment_start > max_comment_start).then(|| {
        format!("Specified comment start ({comment_start}) above maximum ({max_comment_start}) for indent ({indent})")
    })
}

// Huff macro arguments can be: opcodes, constants, macro_args

pub fn format_with_stack_comments(
    func: &Function,
    symbols: &Symbols,
    graph: &IRGraph,
    sources: &[ValueSource],
    assignments: &[(String, CompNodeId)],
    steps: Vec<Step>,
    comment_start: usize,
    indent: usize,
) -> String {
    let mut out = format!(
        "#define macro {}({}) = takes({}) returns({}) {{\n",
        func.ident,
        func.macro_args
            .iter()
            .map(|spanned| spanned.inner.clone())
            .collect::<Vec<String>>()
            .join(", "),
        func.inputs.len(),
        func.outputs.len()
    );

    let main_width = comment_start.saturating_sub(indent);
    let indent = " ".repeat(indent);

    let mut stack: Vec<String> = func
        .inputs
        .iter()
        .rev()
        .map(|spanned| spanned.inner.clone())
        .collect();

    let line = format!(
        "{indent}{:<width$}[{}]",
        "// takes:",
        stack.join(", "),
        width = main_width + COMMENT_PREFIX_LEN
    );
    out.push_str(&line);
    out.push('\n');

    for step in steps {
        let op_repr = match step {
            Step::Comp(id, as_variant) => sources[id].huff_repr(symbols, as_variant),
            Step::Dup(depth) => format!("dup{}", depth),
            Step::Swap(depth) => format!("swap{}", depth),
            Step::Pop => "pop".into(),
        };
        // TODO: Generalize
        let op_repr = if op_repr == "diff" { "sub" } else { &op_repr };
        match step {
            Step::Comp(id, _) => {
                let mut args = vec![];
                let node = &graph.nodes[id];
                for _ in 0..node.operands.len() {
                    args.push(stack.pop().expect("Invalid instruction sequence"));
                }
                let assignment = assignments
                    .iter()
                    .find(|(_, statement_id)| *statement_id == id);
                if node.produces_value {
                    let value_repr = match assignment {
                        Some((ident, _)) => ident.clone(),
                        None => match &sources[id] {
                            ValueSource::MacroInvoke(ident, macro_args) => {
                                format!(
                                    "{}<{}>({})",
                                    ident,
                                    macro_args
                                        .iter()
                                        .map(MacroArg::balls_repr)
                                        .collect::<Vec<String>>()
                                        .join(", "),
                                    args.join(", ")
                                )
                            }
                            ValueSource::Op(_) => format!("{}({})", op_repr, args.join(", ")),
                            ValueSource::MacroArg(arg) => arg.balls_repr(),
                            ValueSource::HuffConst(ident) => ident.clone(),
                            ValueSource::Builtin(text) => text.clone(),
                            ValueSource::TopLevelInput(_) => panic!(
                                "Invalid instruction sequence, top-level-input cannot be comp"
                            ),
                        },
                    };
                    stack.push(value_repr);
                }
            }
            Step::Dup(depth) => {
                stack.push(stack[stack.len() - depth].clone());
            }
            Step::Swap(depth) => {
                let last_idx = stack.len() - 1;
                stack.swap(last_idx, last_idx - depth);
            }
            Step::Pop => {
                stack.pop();
            }
        }

        let lone_line = format!("{indent}{}", op_repr);
        let stack_repr = if stack.len() > 17 {
            format!("[..., {}]", stack[stack.len() - 17..].join(", "))
        } else {
            format!("[{}]", stack.join(", "))
        };
        // +1 accounts for the space between the op representation and the stack comment.
        let line = if lone_line.len() + 1 >= comment_start {
            format!(
                "{}\n{indent}//{}{}",
                lone_line,
                " ".repeat(main_width + 1),
                stack_repr
            )
        } else {
            format!("{:<comment_start$}// {}", lone_line, stack_repr)
        };
        out.push_str(&line);
        out.push('\n');
    }

    let line = format!(
        "{indent}{:<width$}[{}]",
        "// returns:",
        stack.join(", "),
        width = main_width + COMMENT_PREFIX_LEN
    );
    out.push_str(&line);
    out.push('\n');

    out.push('}');

    out
}

#[cfg(test)]
mod tests {
    use super::validate_format_params;

    #[test]
    fn validate_format_params_handles_overflow() {
        assert!(validate_format_params(32, usize::MAX).is_some());
    }

    #[test]
    fn validate_format_params_checks_comment_width() {
        assert!(validate_format_params(65532, 0).is_none());
        assert!(validate_format_params(65535, 3).is_none());
        assert!(validate_format_params(65533, 0).is_some());
        assert!(validate_format_params(65536, 4).is_some());
        assert!(validate_format_params(usize::MAX, 0).is_some());
    }
}
