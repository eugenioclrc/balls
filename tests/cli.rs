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
