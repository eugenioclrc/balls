use balls::scheduling::exact::certificate::{decode_witness, encode_witness};
use balls::scheduling::exact::sat::{prove_min_swaps_sat, verify_sat_proof, ENCODING_VERSION};
use balls::scheduling::exact::{
    prove_min_swaps, prove_min_swaps_with_certificate, verify_oracle_certificate,
    verify_swap_witness, OracleCertificate, ProofStatus, SwapSearch,
};
use balls::scheduling::{ir::IRGraph, Step};
use balls::transformer::analysis::{Symbol, Symbols};
use balls::transformer::ir_gen::{gen_ir, ValueSource};
use clap::{Args, ValueEnum};
use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const BUNDLE_VERSION: &str = "balls-swap-proof-v1";
const DEFAULT_MAX_STATES: usize = 100_000;
type ProofResult<T> = Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum Backend {
    #[default]
    Oracle,
    Sat,
}

impl Backend {
    fn name(self) -> &'static str {
        match self {
            Self::Oracle => "oracle",
            Self::Sat => "sat",
        }
    }

    fn encoding(self) -> &'static str {
        match self {
            Self::Oracle => "oracle-closure-v1",
            Self::Sat => ENCODING_VERSION,
        }
    }
}

#[derive(Args)]
pub struct ProofOptions {
    /// Minimize SWAPs per macro and report proof status.
    #[arg(long, requires = "max_stack_depth", conflicts_with = "dijkstra")]
    pub prove_swaps: bool,

    /// Limit distinct oracle states per macro (default 100000).
    #[arg(long, requires = "prove_swaps")]
    proof_max_states: Option<usize>,

    /// Proof backend, defaulting to the forward oracle.
    #[arg(long, value_enum, requires = "prove_swaps")]
    proof_backend: Option<Backend>,

    /// Write witnesses and certificates to a fresh subdirectory per macro.
    #[arg(long, requires = "prove_swaps")]
    proof_dir: Option<PathBuf>,

    /// Read candidate steps from DIR/MACRO/witness.steps.
    #[arg(long, requires = "prove_swaps")]
    proof_seed: Option<PathBuf>,

    /// Verify one macro's proof bundle against the supplied BALLS source.
    #[arg(long, conflicts_with_all = ["prove_swaps", "max_stack_depth", "output_path", "dijkstra"])]
    pub verify_swap_proof: Option<PathBuf>,
}

impl ProofOptions {
    pub fn validate(&self) -> ProofResult<()> {
        if let Some(path) = &self.proof_seed {
            if !path.is_dir() {
                return Err(
                    format!("Proof seed directory does not exist: {}", path.display()).into(),
                );
            }
        }
        Ok(())
    }

    pub fn schedule(
        &self,
        name: &str,
        graph: &IRGraph,
        sources: &[ValueSource],
        depth: usize,
    ) -> ProofResult<Vec<Step>> {
        let backend = self.proof_backend.unwrap_or_default();
        let max_states = self.proof_max_states.unwrap_or(DEFAULT_MAX_STATES);
        let seed = self.read_seed(name)?;
        let mut bundle = None;
        let outcome = match backend {
            Backend::Oracle if self.proof_dir.is_some() => {
                prove_min_swaps_with_certificate(graph, depth, max_states, seed.as_deref())?
            }
            Backend::Oracle => prove_min_swaps(graph, depth, max_states, seed.as_deref())?,
            Backend::Sat => {
                let (seed, states, oracle_lower) = if let Some(seed) = seed {
                    (seed, 0, 0)
                } else {
                    let initial = prove_min_swaps(graph, depth, max_states, None)?;
                    report_if_missing(name, depth, &initial)?;
                    (
                        initial.witness.unwrap(),
                        initial.states,
                        initial.lower_bound,
                    )
                };
                verify_swap_witness(graph, depth, &seed)?;
                let scratch;
                let path = if let Some(root) = &self.proof_dir {
                    bundle.insert(create_bundle(root, name)?)
                } else {
                    scratch = TemporaryBundle::new()?;
                    &scratch.0
                };
                let result = prove_min_swaps_sat(graph, depth, &seed, path)?;
                if let Some(reason) = result.reason {
                    eprintln!("{name}: {reason}");
                }
                SwapSearch {
                    status: if result.optimal {
                        ProofStatus::Optimal
                    } else {
                        ProofStatus::Unproven
                    },
                    upper_bound: Some(verify_swap_witness(graph, depth, &result.witness)?),
                    lower_bound: result.lower_bound.max(oracle_lower),
                    witness: Some(result.witness),
                    states,
                    certificate: None,
                }
            }
        };

        report_if_missing(name, depth, &outcome)?;
        report(name, depth, &outcome);
        let witness = outcome.witness.unwrap();
        if let Some(root) = &self.proof_dir {
            let path = match bundle {
                Some(path) => path,
                None => create_bundle(root, name)?,
            };
            let status = status_name(outcome.status);
            let cost = verify_swap_witness(graph, depth, &witness)?;
            let manifest = format!(
                "{BUNDLE_VERSION}\nmacro={name}\ndepth={depth}\ncost={cost}\nbackend={}\nencoding={}\nstatus={status}\n",
                backend.name(), backend.encoding()
            );
            fs::write(
                path.join("model.txt"),
                model_text(name, depth, graph, sources),
            )?;
            fs::write(path.join("witness.steps"), encode_witness(&witness))?;
            if let Some(certificate) = outcome.certificate {
                fs::write(path.join("closure.txt"), certificate.to_text())?;
            }
            fs::write(path.join("manifest.txt"), manifest)?;
        }
        Ok(witness)
    }

    fn read_seed(&self, name: &str) -> ProofResult<Option<Vec<Step>>> {
        let Some(dir) = &self.proof_seed else {
            return Ok(None);
        };
        let path = dir.join(name).join("witness.steps");
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(decode_witness(&text)?)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}

fn status_name(status: ProofStatus) -> &'static str {
    match status {
        ProofStatus::Optimal => "optimal",
        ProofStatus::Unproven => "unproven",
        ProofStatus::Infeasible => "infeasible",
    }
}

fn report(name: &str, depth: usize, outcome: &SwapSearch) {
    let upper = outcome
        .upper_bound
        .map_or_else(|| "?".into(), |upper| upper.to_string());
    eprintln!(
        "{name}: {} depth={depth} swaps={}..={upper} states={}",
        status_name(outcome.status),
        outcome.lower_bound,
        outcome.states
    );
}

fn report_if_missing(name: &str, depth: usize, outcome: &SwapSearch) -> ProofResult<()> {
    if outcome.witness.is_none() {
        report(name, depth, outcome);
        return Err("no witness available at the requested depth and budget".into());
    }
    Ok(())
}

fn create_bundle(root: &Path, name: &str) -> ProofResult<PathBuf> {
    fs::create_dir_all(root)?;
    let bundle = root.join(name);
    fs::create_dir(&bundle)
        .map_err(|err| format!("Could not create proof bundle {}: {err}", bundle.display()))?;
    Ok(bundle)
}

struct TemporaryBundle(PathBuf);

impl TemporaryBundle {
    fn new() -> io::Result<Self> {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("balls-proof-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

impl Drop for TemporaryBundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn model_text(name: &str, depth: usize, graph: &IRGraph, sources: &[ValueSource]) -> String {
    format!("{BUNDLE_VERSION}\nmacro={name}\ndepth={depth}\n{graph:?}\n{sources:?}\n")
}

pub fn verify_bundle(path: &Path, symbols: &Symbols) -> ProofResult<()> {
    let manifest = fs::read_to_string(path.join("manifest.txt"))?;
    let fields: Vec<_> = manifest.lines().collect();
    let [BUNDLE_VERSION, name, depth, cost, backend, encoding, "status=optimal"] =
        fields.as_slice()
    else {
        return Err("proof manifest is invalid or does not claim optimality".into());
    };
    let name = name.strip_prefix("macro=").ok_or("missing proof macro")?;
    let depth: usize = depth
        .strip_prefix("depth=")
        .ok_or("missing proof depth")?
        .parse()?;
    let cost: u32 = cost
        .strip_prefix("cost=")
        .ok_or("missing proof cost")?
        .parse()?;
    if depth > 1024 {
        return Err("proof depth exceeds the EVM stack limit".into());
    }
    let Some(Symbol::Function(function)) = symbols.get(name).map(|symbol| &symbol.inner) else {
        return Err(
            format!("Macro '{name}' from the proof is absent from the supplied source").into(),
        );
    };
    let (graph, sources, _) = gen_ir(function, symbols);
    if fs::read_to_string(path.join("model.txt"))? != model_text(name, depth, &graph, &sources) {
        return Err("proof model does not match the supplied macro".into());
    }
    let witness = decode_witness(&fs::read_to_string(path.join("witness.steps"))?)?;
    if verify_swap_witness(&graph, depth, &witness)? != cost {
        return Err("witness swap count does not match the proof manifest".into());
    }
    let encoding = encoding
        .strip_prefix("encoding=")
        .ok_or("missing encoding version")?;
    match *backend {
        "backend=oracle" if encoding == Backend::Oracle.encoding() => {
            let text = fs::read_to_string(path.join("closure.txt"))?;
            let certificate = OracleCertificate::from_text(&text)?;
            verify_oracle_certificate(&graph, depth, &witness, &certificate)?;
        }
        "backend=sat" if encoding == Backend::Sat.encoding() => {
            verify_sat_proof(&graph, depth, &witness, path)?;
        }
        _ => return Err("unknown proof backend or encoding".into()),
    }
    eprintln!("verified {name}: optimal depth={depth} swaps={cost}");
    Ok(())
}
