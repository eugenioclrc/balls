use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

mod support;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("balls-test-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("could not create {}: {err}", path.display()),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(path: impl AsRef<Path>, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_balls"))
        .args(args)
        .arg(path.as_ref())
        .output()
        .unwrap()
}

fn compile_source(source: &str, args: &[&str]) -> Output {
    let dir = TempDir::new();
    let path = dir.0.join("input.balls");
    fs::write(&path, source).unwrap();
    compile(&path, args)
}

#[test]
fn stdout_contains_only_huff() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/just_dup.balls");
    let normal = compile(&source, &[]);
    let verbose = compile(&source, &["--verbose"]);
    assert!(normal.status.success(), "{normal:?}");
    assert!(verbose.status.success(), "{verbose:?}");
    assert_eq!(normal.stdout, verbose.stdout);

    let huff = String::from_utf8(normal.stdout).unwrap();
    assert!(huff.starts_with("#define macro DUP_STUFF"));
    assert!(huff.trim_end().ends_with('}'));
    assert!(!huff.contains("Done"));

    let normal_stderr = String::from_utf8_lossy(&normal.stderr);
    assert!(normal_stderr.contains("Done"), "{normal_stderr}");
    let verbose_stderr = String::from_utf8_lossy(&verbose.stderr);
    for message in ["Done", "Lexing + parsing", "Scheduling"] {
        assert!(verbose_stderr.contains(message), "{verbose_stderr}");
    }
}

#[test]
fn readme_examples_match_compiler_output() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    for name in ["just_dup", "transfer_ma"] {
        let path = root.join(format!("examples/{name}.balls"));
        let source = fs::read_to_string(&path).unwrap();
        let output = compile(&path, &[]);
        assert!(output.status.success(), "{output:?}");
        let huff = String::from_utf8(output.stdout).unwrap();
        for (language, code) in [("text", source), ("huff", huff)] {
            let block = format!("```{language}\n{}\n```", code.trim());
            assert!(
                readme.contains(&block),
                "README.md is out of date for {name}. Expected this block:\n{block}"
            );
        }
    }
}

#[test]
fn syntax_diagnostics_go_to_stderr() {
    let output = compile_source("fn BAD() { = }", &[]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Unexpected token"), "{stderr}");
}

#[test]
fn malformed_source_reports_a_diagnostic() {
    for (source, message, location) in [
        ("fn INCOMPLETE() {", "Unexpected EOF", "1:18"),
        (
            "fn INCOMPLETE() {\n// última línea 🧪\n",
            "Unexpected EOF",
            "2:19",
        ),
        ("fn BAD() { MISSING() }", "MISSING", "1:12"),
        ("fn BAD() { @ }", "Unexpected character", "1:12"),
    ] {
        let output = compile_source(source, &[]);
        assert!(!output.status.success(), "{source}: {output:?}");
        assert!(output.stdout.is_empty(), "{source}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{source}: {stderr}");
        assert!(
            stderr.contains(&format!("input.balls:{location}")),
            "{source}: {stderr}"
        );
        assert!(!stderr.contains("panicked"), "{source}: {stderr}");
    }
}

#[test]
fn multiple_outputs_report_macro_and_count() {
    let source = "fn PAIR(a, b) -> (a, b) {}\nfn CALLER() { PAIR(1, 2) }";
    let output = compile_source(source, &[]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("PAIR") && stderr.contains("2 outputs"),
        "{stderr}"
    );
    assert!(stderr.contains("input.balls:2:15"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn invalid_format_arguments_report_a_diagnostic() {
    let output = compile_source("fn EMPTY() {}", &["--comment", "3"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("comment") && stderr.contains("minimum (16)"),
        "{stderr}"
    );
    assert!(!stderr.contains("panicked"), "{stderr}");

    let output = compile_source("fn EMPTY() {}", &["--indent", "4", "--comment", "16"]);
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn comment_width_overflow_reports_a_diagnostic() {
    for (indent, comment, maximum) in [("0", "65533", "65532"), ("4", "65536", "65535")] {
        let output = compile_source(
            "fn INCREMENT(x) -> (out) { out = add(x, 1) }",
            &["--indent", indent, "--comment", comment],
        );
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("above maximum ({maximum})")),
            "{stderr}"
        );
        assert!(!stderr.contains("panicked"), "{stderr}");
    }
}

#[test]
fn keyword_prefix_is_part_of_identifier() {
    let output = compile_source(
        "fn stack_helper() {}
         fn KEEP(reads_count) -> (reads_count) {}
         fn PRIME(reads_count') -> (reads_count') {}",
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    let huff = String::from_utf8(output.stdout).unwrap();
    for text in [
        "#define macro stack_helper",
        "[reads_count]",
        "[reads_count']",
    ] {
        assert!(huff.contains(text), "{huff}");
    }

    let reserved = compile_source("fn stack() {}", &[]);
    assert!(!reserved.status.success(), "{reserved:?}");
    assert!(reserved.stdout.is_empty(), "{reserved:?}");
    assert!(String::from_utf8_lossy(&reserved.stderr).contains("Unexpected token"));
}

#[test]
fn error_builtin_is_pushed_as_written() {
    let output = compile_source(
        "extern REQUIRE_WITH() stack(2, 0) writes(CONTROL_FLOW)
         fn CHECK(x) -> () { REQUIRE_WITH(x, __ERROR(PanicError)) }",
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    let huff = String::from_utf8(output.stdout).unwrap();
    assert!(huff.contains("    __ERROR(PanicError) "), "{huff}");

    for call in ["__ERROR()", "__ERROR(0x1)", "__ERROR<y>(PanicError)"] {
        let output = compile_source(&format!("fn BAD<y>() -> (e) {{ e = {call} }}"), &[]);
        assert!(!output.status.success(), "{call}: {output:?}");
        assert!(output.stdout.is_empty(), "{call}: {output:?}");
    }
}

#[test]
fn invalid_selector_arguments_report_a_diagnostic() {
    for argument in [
        "__FUNC_SIG()",
        "__FUNC_SIG(0x01)",
        r#"__FUNC_SIG("Overflow()", "Other()")"#,
        r#"__FUNC_SIG("Overflow())"#,
        "add(1, 2)",
    ] {
        let source =
            format!("extern REQUIRE(err) stack(1, 0) fn CHECK(ok) {{ REQUIRE<{argument}>(ok) }}");
        let output = compile_source(&source, &[]);
        assert_eq!(output.status.code(), Some(1), "{argument}: {output:?}");
        assert!(output.stdout.is_empty(), "{argument}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Error"),
            "{argument}: {output:?}"
        );
    }
}

#[test]
#[ignore = "requires Huff Neo (hnc)"]
fn huff_neo_executes_generated_code() {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compiler_semantics.balls");
    let assertions = include_bytes!("fixtures/compiler_semantics.huff");

    for (scheduler, args) in [("default", &[][..]), ("Dijkstra", &["--dijkstra"][..])] {
        let compiled = compile(&source, args);
        assert!(compiled.status.success(), "{scheduler}: {compiled:?}");

        let dir = TempDir::new();
        let path = dir.0.join("compiler_semantics.huff");
        let mut huff = compiled.stdout;
        huff.extend_from_slice(assertions);
        fs::write(&path, huff).unwrap();

        let tested = Command::new("hnc")
            .current_dir(&dir.0)
            .arg(&path)
            .args(["test", "--no-proxy", "--format", "json"])
            .output()
            .expect("failed to run Huff Neo (hnc)");
        let report = String::from_utf8_lossy(&tested.stdout);
        let stderr = String::from_utf8_lossy(&tested.stderr);
        assert!(tested.status.success(), "{scheduler}: {report}\n{stderr}");
        let expected = [
            "TEST_READ_WORD",
            "TEST_DELTA",
            "TEST_PANIC_SELECTOR",
            "TEST_ERROR_SELECTORS",
        ];
        for name in expected {
            assert!(
                report.contains(&format!("\"name\": \"{name}\"")),
                "{scheduler}: {report}"
            );
        }
        assert_eq!(
            report.matches("\"passed\": true").count(),
            expected.len(),
            "{scheduler}: {report}"
        );
    }
}

#[test]
#[ignore = "requires Huff Neo (hnc)"]
fn huff_neo_executes_merkle_template() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let template = fs::read_to_string(examples.join("merkle.huff")).unwrap();

    for (scheduler, args) in [("default", &[][..]), ("Dijkstra", &["--dijkstra"][..])] {
        let dir = TempDir::new();
        let path = dir.0.join("merkle.huff");
        fs::write(
            &path,
            format!("{template}\n{}", include_str!("fixtures/merkle.huff")),
        )
        .unwrap();
        let args = [args, &["--output-path", path.to_str().unwrap()]].concat();
        let compiled = compile(examples.join("merkle.balls"), &args);
        assert!(compiled.status.success(), "{scheduler}: {compiled:?}");

        let tested = Command::new("hnc")
            .current_dir(&dir.0)
            .arg(&path)
            .args(["test", "--no-proxy", "--format", "json"])
            .output()
            .expect("failed to run Huff Neo (hnc)");
        let report = String::from_utf8_lossy(&tested.stdout);
        let stderr = String::from_utf8_lossy(&tested.stderr);
        assert!(tested.status.success(), "{scheduler}: {report}\n{stderr}");
        assert_eq!(
            report.matches("\"passed\": true").count(),
            5,
            "{scheduler}: {report}"
        );
    }
}

#[test]
fn prove_swaps_reports_outcome_without_polluting_huff() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/min_swaps.balls");
    let output = compile(&source, &["--prove-swaps", "--max-stack-depth", "5"]);
    assert!(output.status.success(), "{output:?}");
    let huff = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        huff.lines()
            .filter(|line| line.trim_start().starts_with("swap"))
            .count(),
        2
    );
    assert!(!huff.contains("optimal"));
    let log = String::from_utf8(output.stderr).unwrap();
    for name in ["EX", "KEEP_MIDDLE"] {
        assert!(
            log.contains(&format!("{name}: optimal depth=5 swaps=1..=1")),
            "{log}"
        );
    }

    let legacy = compile_source(
        "fn KEEP_MIDDLE(a, b, c) -> (b) {}",
        &["--dijkstra", "--max-stack-depth", "3"],
    );
    assert!(legacy.status.success(), "{legacy:?}");
    assert_eq!(
        String::from_utf8(legacy.stdout)
            .unwrap()
            .matches("swap")
            .count(),
        1
    );
}

#[test]
fn proof_requires_explicit_depth_and_leaves_output_intact_without_a_witness() {
    let missing_depth = compile_source("fn EMPTY() {}", &["--prove-swaps"]);
    assert!(!missing_depth.status.success());
    assert!(String::from_utf8_lossy(&missing_depth.stderr).contains("--max-stack-depth"));

    let dir = TempDir::new();
    let target = dir.0.join("target.huff");
    let previous = "// balls-insert-start\nold\n// balls-insert-end\n";
    fs::write(&target, previous).unwrap();
    let output = compile_source(
        "fn KEEP_MIDDLE(a, b, c) -> (b) {}",
        &[
            "--prove-swaps",
            "--max-stack-depth",
            "3",
            "--proof-max-states",
            "0",
            "--output-path",
            target.to_str().unwrap(),
        ],
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("unproven"));
    assert_eq!(fs::read_to_string(target).unwrap(), previous);
}

#[test]
fn swap_proof_verifies_only_against_its_original_model() {
    let dir = TempDir::new();
    let source = dir.0.join("input.balls");
    let original = "fn EX(a, b, c, d, e) -> (e, d, c) { mstore(a, b) }";
    fs::write(&source, original).unwrap();
    let proofs = dir.0.join("proofs");
    let generated = compile(
        &source,
        &[
            "--prove-swaps",
            "--max-stack-depth",
            "5",
            "--proof-dir",
            proofs.to_str().unwrap(),
        ],
    );
    assert!(generated.status.success(), "{generated:?}");
    let proof = proofs.join("EX");
    let verify = ["--verify-swap-proof", proof.to_str().unwrap()];
    let result = compile(&source, &verify);
    assert!(result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("verified EX"));

    fs::write(&source, original.replace("mstore", "mstore8")).unwrap();
    assert!(!compile(&source, &verify).status.success());
    fs::write(&source, original).unwrap();
    fs::write(proof.join("witness.steps"), "swap 17\n").unwrap();
    assert!(!compile(&source, &verify).status.success());
}

#[test]
fn zero_swap_sat_proof_binds_the_depth() {
    let dir = TempDir::new();
    let source = dir.0.join("input.balls");
    fs::write(&source, "fn PASS_THROUGH(a) -> (a) {}").unwrap();
    let generated = compile(
        &source,
        &[
            "--prove-swaps",
            "--proof-backend",
            "sat",
            "--max-stack-depth",
            "1",
            "--proof-dir",
            dir.0.to_str().unwrap(),
        ],
    );
    assert!(generated.status.success(), "{generated:?}");
    let proof = dir.0.join("PASS_THROUGH");
    let args = ["--verify-swap-proof", proof.to_str().unwrap()];
    assert!(compile(&source, &args).status.success());

    let path = proof.join("manifest.txt");
    let manifest = fs::read_to_string(&path).unwrap();
    fs::write(path, manifest.replace("depth=1", "depth=2")).unwrap();
    let rejected = compile(&source, &args);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("proof model does not match"));
}

#[test]
fn unavailable_sat_solver_preserves_the_oracle_bounds() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/min_swaps.balls");
    let empty_path = TempDir::new();
    let result = Command::new(env!("CARGO_BIN_EXE_balls"))
        .args([
            "--prove-swaps",
            "--proof-backend",
            "sat",
            "--max-stack-depth",
            "5",
        ])
        .arg(source)
        .env("PATH", &empty_path.0)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(!result.stdout.is_empty());
    let log = String::from_utf8(result.stderr).unwrap();
    for name in ["EX", "KEEP_MIDDLE"] {
        assert!(
            log.contains(&format!("{name}: unproven depth=5 swaps=1..=1")),
            "{log}"
        );
    }
}

#[test]
#[ignore = "requires Huff Neo (hnc)"]
fn huff_neo_executes_min_swap_witnesses() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/min_swaps.balls");
    let generated = compile(&source, &["--prove-swaps", "--max-stack-depth", "5"]);
    assert!(generated.status.success(), "{generated:?}");
    let dir = TempDir::new();
    let path = dir.0.join("min_swaps.huff");
    let mut huff = generated.stdout;
    huff.extend_from_slice(include_bytes!("fixtures/min_swaps.huff"));
    fs::write(&path, huff).unwrap();

    let tested = Command::new("hnc")
        .current_dir(&dir.0)
        .arg(&path)
        .args(["test", "--no-proxy", "--format", "json"])
        .output()
        .expect("failed to run Huff Neo (hnc)");
    assert!(tested.status.success(), "{tested:?}");
    let report = String::from_utf8(tested.stdout).unwrap();
    assert_eq!(report.matches("\"passed\": true").count(), 2, "{report}");
}

#[test]
#[ignore = "requires CaDiCaL and drat-trim"]
fn sat_cli_exports_independently_verifiable_proofs() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/min_swaps.balls");
    let dir = TempDir::new();
    let oracle = dir.0.join("oracle");
    let sat = dir.0.join("sat");
    let oracle_args = [
        "--prove-swaps",
        "--max-stack-depth",
        "5",
        "--proof-dir",
        oracle.to_str().unwrap(),
    ];
    let generated = compile(&source, &oracle_args);
    assert!(generated.status.success(), "{generated:?}");

    let sat_args = [
        "--prove-swaps",
        "--proof-backend",
        "sat",
        "--max-stack-depth",
        "5",
        "--proof-max-states",
        "0",
        "--proof-seed",
        oracle.to_str().unwrap(),
        "--proof-dir",
        sat.to_str().unwrap(),
    ];
    let generated = compile(&source, &sat_args);
    assert!(generated.status.success(), "{generated:?}");
    let log = String::from_utf8(generated.stderr).unwrap();
    for name in ["EX", "KEEP_MIDDLE"] {
        assert!(
            log.contains(&format!("{name}: optimal depth=5 swaps=1..=1")),
            "{log}"
        );
        let path = sat.join(name);
        assert!(path.join("lower.cnf").is_file());
        assert!(path.join("lower.drat").is_file());
        let verified = compile(&source, &["--verify-swap-proof", path.to_str().unwrap()]);
        assert!(verified.status.success(), "{verified:?}");
        assert!(verified.stdout.is_empty());
        fs::write(path.join("lower.drat"), "").unwrap();
        assert!(
            !compile(&source, &["--verify-swap-proof", path.to_str().unwrap()])
                .status
                .success()
        );
    }
}

#[test]
fn output_ignores_thread_count() {
    // Both searches reach the parallel batches, and the second one falls back to the heuristic.
    let cases = [
        (
            "fn F(a, b, c, d, e, f, g, h, i, j) -> (a, c, b) {}",
            &["--dijkstra"][..],
        ),
        (
            "fn F(a, b, c, d, e, f, g, h, i, j, k, l, m, n) -> (a, b, c, d, e, f, g) {}",
            &[][..],
        ),
    ];
    for (source, args) in cases {
        let dir = TempDir::new();
        let path = dir.0.join("source.balls");
        fs::write(&path, source).unwrap();
        let run = |threads: &str| {
            let output = Command::new(env!("CARGO_BIN_EXE_balls"))
                .env("RAYON_NUM_THREADS", threads)
                .args(args)
                .arg(&path)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            output.stdout
        };
        let sequential = run("1");
        // Each process also draws new ahash seeds, which decide the shard of every state.
        assert_eq!(sequential, run("4"));
        assert_eq!(sequential, run("4"));
    }
}

#[test]
fn parallel_macros_keep_order_and_first_error() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/Math.balls");
    let sequential = Command::new(env!("CARGO_BIN_EXE_balls"))
        .env("RAYON_NUM_THREADS", "1")
        .arg(&source)
        .output()
        .unwrap();
    let parallel = compile(&source, &[]);
    assert!(parallel.status.success(), "{parallel:?}");
    assert_eq!(sequential.stdout, parallel.stdout);

    let failing = "fn B(a, b) -> (a, b) {} fn A(a, b) -> (a, b) {} fn C(a, b) -> (a, b) {}";
    for _ in 0..4 {
        let output = compile_source(failing, &["--max-stack-depth", "1"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            stderr.starts_with("Failed to schedule macro A:"),
            "{stderr}"
        );
    }
}

fn compile_into(huff: &str) -> (Output, String) {
    let dir = TempDir::new();
    let source = dir.0.join("input.balls");
    fs::write(&source, "fn F() {}").unwrap();
    let target = dir.0.join("target.huff");
    fs::write(&target, huff).unwrap();
    let output = compile(&source, &["--output-path", target.to_str().unwrap()]);
    let written = fs::read_to_string(&target).unwrap();
    (output, written)
}

#[test]
fn output_path_errors_report_a_diagnostic() {
    let dir = TempDir::new();
    let source = dir.0.join("input.balls");
    fs::write(&source, "fn F() {}").unwrap();
    let missing = dir.0.join("missing.huff");
    let output = compile(&source, &["--output-path", missing.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(stderr.contains("Failed to read"), "{stderr}");
    assert!(!missing.exists());

    for huff in [
        "#define macro MAIN() = takes(0) returns(0) {}\n",
        "head\r\n// balls-insert-start\r\nold\r\n// balls-insert-end\r\ntail\r\n",
        "head\n// balls-insert-end\nmiddle\n// balls-insert-start\ntail\n",
    ] {
        let (output, written) = compile_into(huff);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{huff:?}: {output:?}");
        assert!(!stderr.contains("panicked"), "{huff:?}: {stderr}");
        assert!(stderr.contains("balls-insert"), "{huff:?}: {stderr}");
        assert_eq!(written, huff);
    }
}

#[test]
fn output_path_replaces_only_the_first_marked_region() {
    let (output, written) = compile_into(
        "head\n// balls-insert-start\nold\n// balls-insert-end\ntail\n\
         // balls-insert-start\nkeep\n// balls-insert-end\n",
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        written.starts_with("head\n// balls-insert-start\n#define macro F()"),
        "{written}"
    );
    assert!(
        written.ends_with(
            "}\n// balls-insert-end\ntail\n// balls-insert-start\nkeep\n// balls-insert-end\n"
        ),
        "{written}"
    );
    assert!(!written.contains("old"), "{written}");
}

#[test]
fn every_example_compiles() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut sources: Vec<_> = fs::read_dir(examples)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "balls"))
        .collect();
    sources.sort();
    assert!(!sources.is_empty());
    for source in sources {
        let output = compile(&source, &[]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}: {output:?}",
            source.display()
        );
        assert!(
            output.stdout.starts_with(b"#define macro"),
            "{}: {output:?}",
            source.display()
        );
    }
}

#[test]
fn semantic_errors_report_their_diagnostics() {
    for (source, fragment) in [
        ("fn A() {} fn A() {}", "Duplicate top-level identifier 'A'"),
        (
            "extern M() stack(0, 2)",
            "External macro 'M' declares 2 outputs",
        ),
        (
            "fn A(a, a) {}",
            "Duplicate function argument identifier 'a'",
        ),
        (
            "fn A<z>() { z = 1 }",
            "Cannot assign to an immutable identifier",
        ),
        ("const C fn A() { C() }", "'C' cannot be called"),
        (
            "fn A() { mstore(1) }",
            "'mstore' expects 2 stack arguments, got 1",
        ),
        (
            "fn A() -> (x) { x = mstore(0, 1) }",
            "The opcode 'mstore' does not return a value",
        ),
        (
            "extern M() stack(0, 0) reads(MEMORY) writes(MEMORY)",
            "Duplicate reads-writes identifier 'MEMORY'",
        ),
        (
            "extern M() stack(0, 0) reads(NOPE)",
            "Undeclared dependency 'NOPE'",
        ),
        ("fn A() { nope() }", "Undeclared callable 'nope'"),
        ("// ñandú 😀\nfn A() -> (b) {}", ":2:12"),
        ("fn A( {}", "Unclosed delimiter"),
    ] {
        let output = compile_source(source, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{source}: {output:?}");
        assert!(output.stdout.is_empty(), "{source}: {output:?}");
        assert!(stderr.contains(fragment), "{source}: {stderr}");
    }
}

#[test]
fn unused_inputs_compile_quickly() {
    let inputs: Vec<_> = (1..=12).map(|i| format!("a{i}")).collect();
    let source = format!("fn WIDE({}) {{}}", inputs.join(", "));
    for args in [&[][..], &["--dijkstra"][..]] {
        let output = support::run_balls(&source, args, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("{args:?}: no result within 10 s"));
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        let huff = String::from_utf8(output.stdout).unwrap();
        assert_eq!(huff.matches("    pop").count(), 12, "{args:?}: {huff}");
    }
}

#[test]
#[ignore = "known bug: deep nesting overflows the stack"]
fn deeply_nested_expression_reports_a_diagnostic() {
    let depth = 3000;
    let source = format!(
        "fn F(a) -> (x) {{ x = {}a{} }}",
        "iszero(".repeat(depth),
        ")".repeat(depth)
    );
    let output =
        support::run_balls(&source, &[], Duration::from_secs(30)).expect("no result within 30 s");
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn output_path_fills_an_empty_marked_region() {
    let (output, written) =
        compile_into("head\n// balls-insert-start\n// balls-insert-end\ntail\n");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        written.starts_with("head\n// balls-insert-start\n#define macro F()"),
        "{written}"
    );
    assert!(
        written.ends_with("}\n// balls-insert-end\ntail\n"),
        "{written}"
    );
}
