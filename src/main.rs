mod proof;

use balls::huff_formatter;
use balls::parser::error_printing::{print_errors, print_lex_errors, print_semantic_errors};
use balls::parser::types::{resolve_span_span, Span};
use balls::parser::{lexer, parser};
use balls::scheduling::astar::AStarScheduler;
use balls::scheduling::schedulers::{Dijkstra, Guessooor};
use balls::transformer::analysis::{validate_and_get_symbols, Symbol, Symbols};
use balls::transformer::ir_gen::gen_ir;
use balls::TimeDelta;
use clap::Parser;
use std::time::Instant;

const DEFAULT_GUESSOR_FACTOR: f32 = 0.035;
const DEFAULT_COMMENT_START: usize = 32;

#[derive(Parser)]
#[clap(
    author = "philogy",
    version = "0.0.1",
    about = "BALLS is a light-weight DSL aimed at giving experts full control over their bytecode while providing some zero-cost abstractions like variable assignments."
)]
struct Cli {
    #[clap(default_value = "ma.balls")]
    file_path: String,

    #[clap(short, long)]
    dijkstra: bool,

    #[clap(short, long, default_value_t=DEFAULT_GUESSOR_FACTOR)]
    guess: f32,

    #[clap(short, long, default_value_t=DEFAULT_COMMENT_START, help="Character offset at which the // for the stack comment starts")]
    comment: usize,

    #[clap(short, long, default_value_t = 4)]
    indent: usize,

    #[clap(short, long, help = "Maximum stack depth (default 1024)")]
    max_stack_depth: Option<usize>,

    #[clap(flatten)]
    proof: proof::ProofOptions,

    #[clap(short, long, help = "The path to which to write the output")]
    output_path: Option<String>,

    #[clap(
        short,
        long,
        help = "Whether or not to display additional performance information"
    )]
    verbose: bool,
}

const BALLS_INSERT_START: &str = "// balls-insert-start\n";
const BALLS_INSERT_END: &str = "\n// balls-insert-end";

fn splice_into_huff(path: &str, content_to_inject: String) -> Result<(), String> {
    let content =
        std::fs::read_to_string(path).map_err(|_| format!("Failed to read file {}", path))?;
    let start_index = content
        .find(BALLS_INSERT_START)
        .ok_or(format!("Could not find \"{}\"", BALLS_INSERT_START))?
        + BALLS_INSERT_START.len();
    let end_index = content
        .find(BALLS_INSERT_END)
        .ok_or(format!("Could not find \"{}\"", BALLS_INSERT_END))?;

    let new_content = format!(
        "{}{}{}",
        &content[..start_index],
        content_to_inject,
        &content[end_index..]
    );

    std::fs::write(path, new_content).map_err(|_| format!("Failed to write file {}", path))?;

    Ok(())
}

fn main() {
    let args = Cli::parse();

    let total = Instant::now();

    let max_stack_depth = args.max_stack_depth.unwrap_or(1024);
    if max_stack_depth > 1024 {
        eprintln!("Maximum stack depth must be at most 1024 (got {max_stack_depth})");
        std::process::exit(1);
    }
    if let Err(error) = args.proof.validate() {
        eprintln!("{error}");
        std::process::exit(1);
    }

    if let Some(message) = huff_formatter::validate_format_params(args.comment, args.indent) {
        eprintln!("{message}");
        std::process::exit(1);
    }

    let file_path = &args.file_path;
    let src = std::fs::read_to_string(file_path).unwrap_or_else(|err| {
        eprintln!("Failed to read {file_path}: {err}");
        std::process::exit(1);
    });

    let start = Instant::now();
    let spanned_tokens = lexer::lex(&src).unwrap_or_else(|errors| {
        print_lex_errors(&src, file_path, errors);
        std::process::exit(1);
    });

    let tokens = spanned_tokens.iter().map(|t| t.inner.clone()).collect();
    let (maybe_ast_nodes, errs) = parser::parse_tokens(tokens);
    let eof = src.chars().count();
    let resolve = |span: &Span| {
        if span.start >= spanned_tokens.len() {
            eof..eof
        } else {
            resolve_span_span(span, &spanned_tokens)
        }
    };
    let errored = print_errors(&src, file_path, errs, resolve);

    if errored {
        std::process::exit(1);
    }
    let parse_lex_time = start.elapsed().as_secs_f64();

    if let Some(ast_nodes) = maybe_ast_nodes {
        let symbols: Symbols = validate_and_get_symbols(ast_nodes).unwrap_or_else(|errors| {
            print_semantic_errors(&src, file_path, errors, resolve);
            std::process::exit(1);
        });

        if let Some(path) = &args.proof.verify_swap_proof {
            if let Err(error) = proof::verify_bundle(path, &symbols) {
                eprintln!("Could not verify swap proof: {error}");
                std::process::exit(1);
            }
            return;
        }

        let mut ball_macros: Vec<String> = Vec::new();

        let schedule_summaries: Vec<_> = symbols
            .values()
            .filter_map(|symbol| match &symbol.inner {
                Symbol::Function(func) => Some(func),
                _ => None,
            })
            .map(|func| {
                let start = Instant::now();
                let (ir_graph, value_sources, assignments) = gen_ir(func, &symbols);
                let preprocessing_time = start.elapsed().as_secs_f64();

                let (steps, tracker) = if args.proof.prove_swaps {
                    let steps = args
                        .proof
                        .schedule(&func.ident, &ir_graph, &value_sources, max_stack_depth)
                        .unwrap_or_else(|error| {
                            eprintln!("Failed to prove swaps for {}: {error}", func.ident);
                            std::process::exit(1);
                        });
                    (steps, None)
                } else {
                    let schedule = if args.dijkstra {
                        Dijkstra.try_schedule(&ir_graph, max_stack_depth)
                    } else {
                        Guessooor::new(args.guess).try_schedule(&ir_graph, max_stack_depth)
                    };
                    let (steps, tracker) = schedule.unwrap_or_else(|err| {
                        eprintln!("Failed to schedule macro {}: {err}", func.ident);
                        std::process::exit(1);
                    });
                    (steps, Some(tracker))
                };

                let output = huff_formatter::format_with_stack_comments(
                    func,
                    &symbols,
                    &ir_graph,
                    value_sources.as_slice(),
                    assignments.as_slice(),
                    steps,
                    args.comment,
                    args.indent,
                );

                ball_macros.push(output);

                (func.ident.clone(), tracker, preprocessing_time)
            })
            .collect();

        let full_balls = ball_macros.join("\n\n");
        match args.output_path {
            None => println!("{}", full_balls),
            Some(output_path) => {
                splice_into_huff(&output_path, full_balls).unwrap();
                if args.verbose {
                    eprintln!("✅ Successfully inserted result into {}\n", &output_path);
                }
            }
        }

        if args.verbose {
            eprintln!("\nLexing + parsing: {}", parse_lex_time.humanize_seconds());
            for (name, tracker, preprocessing_time) in schedule_summaries {
                eprintln!("{}:", name);
                eprintln!(
                    "  Macro pre-processing: {}",
                    preprocessing_time.humanize_seconds()
                );
                if let Some(tracker) = tracker {
                    tracker.report(2);
                }
            }
        }

        eprintln!(
            "✨ Done '{}' in {}",
            args.file_path,
            total.elapsed().as_secs_f64().humanize_seconds()
        );
    }
}
