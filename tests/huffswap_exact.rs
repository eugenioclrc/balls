use balls::huff_formatter::format_with_stack_comments;
use balls::parser::{lexer::lex, parser::parse_tokens};
use balls::scheduling::astar::AStarScheduler;
use balls::scheduling::exact::certificate::{decode_witness, encode_witness};
use balls::scheduling::exact::sat::prove_min_swaps_sat;
use balls::scheduling::exact::{
    prove_min_swaps_with_certificate, verify_oracle_certificate, verify_swap_witness,
    OracleCertificate, ProofStatus,
};
use balls::scheduling::schedulers::{Dijkstra, Guessooor};
use balls::scheduling::Step;
use balls::transformer::analysis::{validate_and_get_symbols, Symbol, Symbols};
use balls::transformer::ir_gen::gen_ir;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const HUFFSWAP_COMMIT: &str = "ccdd372d0a1f38a41e01c593255951f10a98660a";
const CALC_AMOUNT_IN: &str = "_CALC_AMOUNT_IN";
const MAX_STATES: usize = 100_000;
const COLUMNS: &str = "file\tmacro\tdepth\tbackend\tstatus\tlower_bound\tupper_bound\tswaps_emitted\tstates\tevidence_bytes\telapsed_ms\tpeak_rss_kib\tstop";

fn symbols(path: &Path) -> Symbols {
    let source = fs::read_to_string(path).unwrap();
    let tokens = lex(&source).unwrap().into_iter().map(|t| t.inner).collect();
    let (ast, errors) = parse_tokens(tokens);
    assert!(errors.is_empty(), "{}: {errors:?}", path.display());
    validate_and_get_symbols(ast.unwrap()).unwrap()
}

#[derive(Debug)]
struct Case {
    file: PathBuf,
    name: String,
    depth: usize,
}

impl Case {
    fn directory(&self, results: &Path, backend: &str) -> PathBuf {
        results
            .join(format!("D{}", self.depth))
            .join(&self.file)
            .join(&self.name)
            .join(backend)
    }
}

fn inventory(checkout: &Path) -> Vec<Case> {
    let git = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(checkout)
        .output()
        .unwrap();
    assert!(git.status.success());
    assert_eq!(
        String::from_utf8(git.stdout).unwrap().trim(),
        HUFFSWAP_COMMIT
    );

    let mut files = Vec::new();
    for group in fs::read_dir(checkout.join("src")).unwrap() {
        let directory = group.unwrap().path();
        if !directory.is_dir() {
            continue;
        }
        for source in fs::read_dir(directory).unwrap() {
            let file = source.unwrap().path();
            if file
                .extension()
                .is_some_and(|extension| extension == "balls")
            {
                files.push(file.strip_prefix(checkout).unwrap().to_owned());
            }
        }
    }
    files.sort();
    assert_eq!(files.len(), 20);
    let mut cases = Vec::new();
    for file in files {
        let mut names: Vec<_> = symbols(&checkout.join(&file))
            .into_values()
            .filter_map(|symbol| match symbol.inner {
                Symbol::Function(function) => Some(function.ident),
                _ => None,
            })
            .collect();
        names.sort();
        cases.extend(names.into_iter().map(|name| Case {
            file: file.clone(),
            name,
            depth: 16,
        }));
    }
    assert_eq!(cases.len(), 74);
    let swap = Path::new("src/SWAP/Swap.balls");
    cases.sort_by_key(|case| match (case.file.as_path(), case.name.as_str()) {
        (file, CALC_AMOUNT_IN) if file == swap => 0,
        (file, "KCHECK") if file == swap => 1,
        _ => 2,
    });
    assert_eq!(cases[0].name, CALC_AMOUNT_IN);
    cases.insert(
        0,
        Case {
            file: swap.into(),
            name: CALC_AMOUNT_IN.into(),
            depth: 4,
        },
    );
    cases
}

fn results_dir() -> PathBuf {
    env::var_os("BALLS_HUFFSWAP_RESULTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join(format!("balls-huffswap-{}", std::process::id())))
}

// The child owns all solver processes in its process group. Sample group RSS for the
// memory guard, then use wait4 to catch the peak of short-lived workers on Unix.
const RUN_BOUNDED: &str = r#"
import os, signal, subprocess, sys, time

if sys.platform == 'darwin':
    import ctypes
    libproc = ctypes.CDLL('/usr/lib/libproc.dylib')
    pids = (ctypes.c_int * 64)()
    info = (ctypes.c_uint64 * 12)()

    def group_rss(pgid):
        size = libproc.proc_listpids(2, pgid, pids, ctypes.sizeof(pids))  # PROC_PGRP_ONLY
        return sum(info[1] // 1024 for pid in pids[:size // ctypes.sizeof(ctypes.c_int)]
                   if libproc.proc_pidinfo(pid, 4, ctypes.c_uint64(0), info, ctypes.sizeof(info))
                   == ctypes.sizeof(info))  # PROC_PIDTASKINFO
else:
    def group_rss(pgid):
        processes = subprocess.check_output(['ps', '-axo', 'pgid=,rss='], text=True)
        return sum(int(rss) for group, rss in map(str.split, processes.splitlines())
                   if int(group) == pgid and rss.isdigit())

seconds, limit = map(int, sys.argv[1:3])
with open(sys.argv[3], 'wb') as log:
    start = time.monotonic()
    child = subprocess.Popen(sys.argv[4:], stdout=log, stderr=log, start_new_session=True)
    sampled_peak = 0
    stop = 'none'
    while True:
        pid, status, usage = os.wait4(child.pid, os.WNOHANG)
        if pid:
            break
        memory = group_rss(child.pid)
        sampled_peak = max(sampled_peak, memory)
        if memory >= limit:
            stop = 'memory'
        elif time.monotonic() - start >= seconds:
            stop = 'timeout'
        if stop != 'none':
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            _, status, usage = os.wait4(child.pid, 0)
            break
        time.sleep(0.01)
    child.returncode = os.waitstatus_to_exitcode(status)
    if child.returncode and stop == 'none':
        stop = 'error'
    peak = usage.ru_maxrss // 1024 if sys.platform == 'darwin' else usage.ru_maxrss
    print(f'{(time.monotonic() - start) * 1000:.1f}\t{max(peak, sampled_peak)}\t{stop}')
"#;

fn run_case(
    checkout: &Path,
    results: &Path,
    case: &Case,
    backend: &str,
    seed: Option<&Path>,
    seconds: &str,
) -> String {
    let directory = case.directory(results, backend);
    fs::create_dir_all(&directory).unwrap();
    for file in [
        "row.tsv",
        "witness.steps",
        "macro.huff",
        "closure.txt",
        "lower.cnf",
        "lower.drat",
    ] {
        let path = directory.join(file);
        if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
    let row_file = directory.join("row.tsv");
    let output = Command::new("python3")
        .args(["-c", RUN_BOUNDED, seconds, "524288"])
        .arg(directory.join("worker.log"))
        .arg(env::current_exe().unwrap())
        .args([
            "huffswap_benchmark_worker",
            "--ignored",
            "--exact",
            "--nocapture",
        ])
        .env("BALLS_HUFFSWAP_WORKER_SOURCE", checkout.join(&case.file))
        .env("BALLS_HUFFSWAP_WORKER_MACRO", &case.name)
        .env("BALLS_HUFFSWAP_WORKER_DEPTH", case.depth.to_string())
        .env("BALLS_HUFFSWAP_WORKER_BACKEND", backend)
        .env("BALLS_HUFFSWAP_WORKER_RESULTS", &directory)
        .env(
            "BALLS_HUFFSWAP_WORKER_SEED",
            seed.unwrap_or_else(|| Path::new("")),
        )
        .output()
        .expect("benchmark requires Python 3 on a Unix host");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let process = String::from_utf8(output.stdout).unwrap();
    let row = if process.trim_end().ends_with("\tnone") {
        fs::read_to_string(row_file).unwrap()
    } else {
        let cost = seed.map_or_else(
            || "-".into(),
            |path| {
                let witness = decode_witness(&fs::read_to_string(path).unwrap()).unwrap();
                witness.iter().map(Step::cost).sum::<u32>().to_string()
            },
        );
        format!("unproven\t0\t{cost}\t-\t-\t0")
    };
    let row = format!(
        "{}\t{}\t{}\t{backend}\t{row}\t{}",
        case.file.display(),
        case.name,
        case.depth,
        process.trim_end()
    );
    println!("{row}");
    row
}

fn seed_with_fewest_swaps(results: &Path, case: &Case, backends: &[&str]) -> Option<PathBuf> {
    let mut directories: Vec<_> = backends
        .iter()
        .map(|backend| case.directory(results, backend))
        .collect();
    if case.depth == 16 && case.name == CALC_AMOUNT_IN {
        directories.push(
            results
                .join("D4")
                .join(&case.file)
                .join(&case.name)
                .join("oracle"),
        );
    }
    directories
        .into_iter()
        .filter_map(|directory| {
            let row = fs::read_to_string(directory.join("row.tsv")).ok()?;
            let cost = row.split('\t').nth(2)?.parse::<u32>().ok()?;
            Some((cost, directory.join("witness.steps")))
        })
        .min_by_key(|(cost, _)| *cost)
        .map(|(_, path)| path)
}

#[test]
#[ignore = "requires the pinned HuffSwap checkout and Python 3 on Unix"]
fn huffswap_oracle_benchmark() {
    let checkout =
        PathBuf::from(env::var_os("BALLS_HUFFSWAP_DIR").expect("set BALLS_HUFFSWAP_DIR"))
            .canonicalize()
            .unwrap();
    let results = results_dir();
    fs::create_dir_all(&results).unwrap();
    let report = results.join("oracle.tsv");
    let mut table = String::from(COLUMNS);
    println!("Artifacts: {}\n{COLUMNS}", results.display());
    let references = if env::var_os("BALLS_HUFFSWAP_ANYTIME_BIN").is_some() {
        vec!["dijkstra", "anytime", "guessooor"]
    } else {
        vec!["dijkstra", "guessooor"]
    };
    for case in inventory(&checkout) {
        for backend in &references {
            let row = run_case(&checkout, &results, &case, backend, None, "2");
            table.push('\n');
            table.push_str(&row);
        }
        let seed = seed_with_fewest_swaps(&results, &case, &references);
        let row = run_case(&checkout, &results, &case, "oracle", seed.as_deref(), "20");
        table.push('\n');
        table.push_str(&row);
        fs::write(&report, &table).unwrap();
        if case.depth == 4 {
            assert_eq!(
                row.split('\t').skip(4).take(4).collect::<Vec<_>>(),
                ["optimal", "3", "3", "3"],
                "expected a verified three-swap proof for {case:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires oracle benchmark artifacts, CaDiCaL and drat-trim"]
fn huffswap_sat_benchmark() {
    let checkout =
        PathBuf::from(env::var_os("BALLS_HUFFSWAP_DIR").expect("set BALLS_HUFFSWAP_DIR"))
            .canonicalize()
            .unwrap();
    let results = PathBuf::from(
        env::var_os("BALLS_HUFFSWAP_RESULTS")
            .expect("point BALLS_HUFFSWAP_RESULTS at oracle artifacts"),
    );
    assert!(
        results.join("oracle.tsv").is_file(),
        "run the oracle benchmark first"
    );
    let report = results.join("sat.tsv");
    let mut table = String::from(COLUMNS);
    println!("Artifacts: {}\n{COLUMNS}", results.display());
    for case in inventory(&checkout) {
        let oracle = case.directory(&results, "oracle");
        let oracle_row = fs::read_to_string(oracle.join("row.tsv")).unwrap_or_default();
        if case.name != CALC_AMOUNT_IN
            && case.name != "KCHECK"
            && (oracle_row.starts_with("optimal\t") || oracle_row.starts_with("infeasible\t"))
        {
            continue;
        }
        let seed = seed_with_fewest_swaps(
            &results,
            &case,
            &["oracle", "dijkstra", "anytime", "guessooor"],
        );
        let row = run_case(&checkout, &results, &case, "sat", seed.as_deref(), "95");
        table.push('\n');
        table.push_str(&row);
        fs::write(&report, &table).unwrap();
    }
}

#[test]
#[ignore = "internal child process for the opt-in HuffSwap benchmarks"]
fn huffswap_benchmark_worker() {
    let Some(source) = env::var_os("BALLS_HUFFSWAP_WORKER_SOURCE").map(PathBuf::from) else {
        return;
    };
    let name = env::var("BALLS_HUFFSWAP_WORKER_MACRO").unwrap();
    let depth = env::var("BALLS_HUFFSWAP_WORKER_DEPTH")
        .unwrap()
        .parse()
        .unwrap();
    let backend = env::var("BALLS_HUFFSWAP_WORKER_BACKEND").unwrap();
    let directory = PathBuf::from(env::var_os("BALLS_HUFFSWAP_WORKER_RESULTS").unwrap());
    let seed_path = PathBuf::from(env::var_os("BALLS_HUFFSWAP_WORKER_SEED").unwrap());
    let symbols = symbols(&source);
    let Symbol::Function(function) = &symbols[&name].inner else {
        panic!("expected macro {name}")
    };
    let (graph, sources, assignments) = gen_ir(function, &symbols);
    let seed = (!seed_path.as_os_str().is_empty())
        .then(|| decode_witness(&fs::read_to_string(seed_path).unwrap()).unwrap());
    let mut states = None;
    let mut evidence_bytes = 0;
    let (status, lower_bound, witness) = match backend.as_str() {
        "oracle" => {
            let search =
                prove_min_swaps_with_certificate(&graph, depth, MAX_STATES, seed.as_deref())
                    .unwrap();
            states = Some(search.states);
            let status = match search.status {
                ProofStatus::Optimal => {
                    let witness = search.witness.as_deref().unwrap();
                    let text = search.certificate.unwrap().to_text();
                    verify_oracle_certificate(
                        &graph,
                        depth,
                        witness,
                        &OracleCertificate::from_text(&text).unwrap(),
                    )
                    .unwrap();
                    evidence_bytes = text.len();
                    fs::write(directory.join("closure.txt"), text).unwrap();
                    "optimal"
                }
                ProofStatus::Unproven => "unproven",
                ProofStatus::Infeasible => "infeasible",
            };
            (status, search.lower_bound, search.witness)
        }
        "sat" => match seed {
            Some(steps) => {
                let search = prove_min_swaps_sat(&graph, depth, &steps, &directory).unwrap();
                let status = if search.optimal {
                    evidence_bytes = ["lower.cnf", "lower.drat"]
                        .iter()
                        .filter_map(|name| fs::metadata(directory.join(name)).ok())
                        .map(|metadata| metadata.len() as usize)
                        .sum();
                    "optimal"
                } else {
                    eprintln!("{}", search.reason.unwrap());
                    "unproven"
                };
                (status, search.lower_bound, Some(search.witness))
            }
            None => {
                eprintln!("no validated seed at depth {depth}");
                ("unproven", 0, None)
            }
        },
        "dijkstra" | "guessooor" | "anytime" => {
            let candidate = if backend == "anytime" {
                let output = Command::new(env::var_os("BALLS_HUFFSWAP_ANYTIME_BIN").unwrap())
                    .arg(&source)
                    .arg(&name)
                    .arg(depth.to_string())
                    .output()
                    .unwrap();
                eprint!("{}", String::from_utf8_lossy(&output.stderr));
                output
                    .status
                    .success()
                    .then(|| decode_witness(std::str::from_utf8(&output.stdout).unwrap()).unwrap())
            } else {
                let schedule = if backend == "dijkstra" {
                    Dijkstra.try_schedule(&graph, depth)
                } else {
                    Guessooor::new(0.25).try_schedule(&graph, depth)
                };
                match schedule {
                    Ok((steps, tracker)) => {
                        tracker.report(0);
                        Some(steps)
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        None
                    }
                }
            };
            let valid = candidate.filter(|steps| match verify_swap_witness(&graph, depth, steps) {
                Ok(_) => true,
                Err(error) => {
                    eprintln!("reference witness rejected: {error:?}");
                    false
                }
            });
            ("unproven", 0, valid)
        }
        _ => panic!("unknown backend {backend}"),
    };
    let cost = if let Some(witness) = witness {
        let cost = verify_swap_witness(&graph, depth, &witness).unwrap();
        fs::write(directory.join("witness.steps"), encode_witness(&witness)).unwrap();
        let huff = format_with_stack_comments(
            function,
            &symbols,
            &graph,
            &sources,
            &assignments,
            witness,
            32,
            4,
        );
        fs::write(directory.join("macro.huff"), huff).unwrap();
        cost.to_string()
    } else {
        "-".into()
    };
    let states = states.map_or_else(|| "-".into(), |states| states.to_string());
    fs::write(
        directory.join("row.tsv"),
        format!("{status}\t{lower_bound}\t{cost}\t{cost}\t{states}\t{evidence_bytes}"),
    )
    .unwrap();
}
