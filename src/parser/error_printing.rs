use crate::parser::{tokens::Token, types::Span};
use crate::transformer::analysis::SemanticError;
use ariadne::{Color, Fmt, Label, Report, ReportKind, Source};
use chumsky::error::{Simple, SimpleReason};
use std::hash::Hash;

pub fn print_errors<F>(
    src: &str,
    file_path: &str,
    errs: Vec<Simple<Token>>,
    token_span_resolver: F,
) -> bool
where
    F: FnMut(&Span) -> Span,
{
    print_source_errors(src, file_path, errs, token_span_resolver, "token")
}

pub fn print_lex_errors(src: &str, file_path: &str, errs: Vec<Simple<char>>) {
    print_source_errors(src, file_path, errs, Span::clone, "character");
}

fn print_source_errors<T: ToString + Eq + Hash>(
    src: &str,
    file_path: &str,
    errs: Vec<Simple<T>>,
    mut resolve: impl FnMut(&Span) -> Span,
    input_kind: &str,
) -> bool {
    if errs.is_empty() {
        return false;
    }
    let mut source = (file_path, Source::from(src));
    errs.into_iter()
        .map(|err| err.map(|tok| tok.to_string()))
        .for_each(|err| {
            let src_span = resolve(&err.span());

            let report = Report::build(ReportKind::Error, file_path, src_span.start);

            let main_err_label = (file_path, src_span);

            let report = match err.reason() {
                SimpleReason::Unclosed { span, delimiter } => report
                    .with_message(format!(
                        "Unclosed delimiter {}",
                        delimiter.fg(Color::Yellow)
                    ))
                    .with_label(
                        Label::new((file_path, resolve(span)))
                            .with_message(format!(
                                "Unclosed delimiter {}",
                                delimiter.fg(Color::Yellow)
                            ))
                            .with_color(Color::Yellow),
                    )
                    .with_label(
                        Label::new(main_err_label)
                            .with_message(format!(
                                "Must be closed before this {}",
                                err.found()
                                    .unwrap_or(&"end of file".to_string())
                                    .fg(Color::Red)
                            ))
                            .with_color(Color::Red),
                    ),
                SimpleReason::Unexpected => report
                    .with_message(format!(
                        "{} (expected: [{}])",
                        match err.found() {
                            Some(_) => format!("Unexpected {input_kind} in input"),
                            None => "Unexpected EOF".into(),
                        },
                        err.expected()
                            .map(|expected| match expected {
                                Some(s) => s,
                                None => "<EOF>",
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    ))
                    .with_label(
                        Label::new(main_err_label)
                            .with_message(format!(
                                "Unexpected {input_kind} {}",
                                err.found()
                                    .unwrap_or(&"end of file".to_string())
                                    .fg(Color::Red)
                            ))
                            .with_color(Color::Red),
                    ),

                SimpleReason::Custom(msg) => report.with_message(msg).with_label(
                    Label::new(main_err_label)
                        .with_message(format!("{}", msg.fg(Color::Red)))
                        .with_color(Color::Red),
                ),
            };

            report
                .finish()
                .eprint(&mut source)
                .expect("failed to print error report");
        });

    true
}

pub fn print_semantic_errors(
    src: &str,
    file_path: &str,
    errors: Vec<SemanticError>,
    mut resolve: impl FnMut(&Span) -> Span,
) {
    let mut source = (file_path, Source::from(src));
    for error in errors {
        let (message, span, secondary) = match error {
            SemanticError::DuplicateTopLevelIdentifier(ident, first, second) => (
                format!("Duplicate top-level identifier '{ident}'"),
                second,
                Some((first, "First definition")),
            ),
            SemanticError::HuffMacroMoreThanOneOut(mac) => (
                format!(
                    "External macro '{}' declares {} outputs. At most one is supported.",
                    mac.inner.ident, mac.inner.stack_out
                ),
                mac.span,
                None,
            ),
            SemanticError::DuplicateIdentifier(kind, ident) => (
                format!("Duplicate {kind} identifier '{}'", ident.inner),
                ident.span,
                None,
            ),
            SemanticError::AssigningToImmutableTopLevel(span) => (
                "Cannot assign to an immutable identifier".into(),
                span,
                None,
            ),
            SemanticError::UndeclaredIdentifier(kind, ident) => (
                format!("Undeclared {kind} '{}'", ident.inner),
                ident.span,
                None,
            ),
            SemanticError::CallingNonCallable(ident, definition) => (
                format!("'{}' cannot be called", ident.inner),
                ident.span,
                Some((definition, "Defined here")),
            ),
            SemanticError::CallArgumentMismatch(expected, actual, kind, ident, span) => (
                format!("'{ident}' expects {expected} {kind} arguments, got {actual}"),
                span,
                None,
            ),
            SemanticError::NoOutputFromCall(kind, ident, span) => (
                format!("The {kind} '{ident}' does not return a value"),
                span,
                None,
            ),
            SemanticError::UnsupportedCallOutputCount { ident, count, span } => (
                format!(
                    "Cannot call '{ident}' with {count} outputs. Calls support at most one output."
                ),
                span,
                None,
            ),
            SemanticError::ReadAndWrite(read, write) => (
                format!(
                    "Dependency '{}' is annotated as both read and written",
                    read.inner
                ),
                write.span,
                Some((read.span, "Read annotation")),
            ),
        };
        let span = resolve(&span);
        let mut report = Report::build(ReportKind::Error, file_path, span.start)
            .with_message(message)
            .with_label(Label::new((file_path, span)).with_color(Color::Red));
        if let Some((span, message)) = secondary.filter(|(span, _)| !span.is_empty()) {
            report = report.with_label(
                Label::new((file_path, resolve(&span)))
                    .with_message(message)
                    .with_color(Color::Yellow),
            );
        }
        report
            .finish()
            .eprint(&mut source)
            .expect("failed to print error report");
    }
}
