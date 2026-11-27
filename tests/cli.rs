use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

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
