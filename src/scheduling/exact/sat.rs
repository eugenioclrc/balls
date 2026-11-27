//! Complete bounded-stack reachability queries. Stack slots are top first, with the
//! node count as an empty sentinel. Every action preserves a suffix of empty slots.
use super::{validate_graph, verify_swap_witness};
use crate::scheduling::{ir::IRGraph, Step};
use std::collections::HashSet;
use std::fmt::{self, Write};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const ENCODING_VERSION: &str = "balls-sat-v1";
const CLAUSE_BUDGET: usize = 1_500_000;
const PROOF_BYTE_BUDGET: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct SatError(String);

impl fmt::Display for SatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SatError {}
impl From<io::Error> for SatError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}
pub type EncodingError = SatError;

/// Between two computations/swaps, each adjacent DUP/POP cancels. The remaining
/// POP* DUP* interval has at most 2D steps. NOP padding reaches this exact horizon.
pub fn complete_horizon(ops: usize, swap_cap: u32, depth: usize) -> Result<usize, EncodingError> {
    let horizon = ops.checked_add(swap_cap as usize).and_then(|anchors| {
        if depth == 0 {
            return Some(anchors);
        }
        depth
            .checked_mul(2)?
            .checked_mul(anchors.checked_add(1)?)?
            .checked_add(anchors)
    });
    horizon.ok_or_else(|| SatError("complete SAT horizon overflow".into()))
}

#[derive(Debug)]
pub struct SwapCnf {
    pub dimacs: String,
    actions: Vec<Option<Step>>,
    choices: Vec<Vec<i32>>,
}

impl SwapCnf {
    pub fn decode(&self, output: &str) -> Result<Vec<Step>, SatError> {
        let mut selected = HashSet::new();
        for line in output.lines().filter_map(|line| line.strip_prefix("v ")) {
            for token in line.split_ascii_whitespace() {
                let lit: i32 = token
                    .parse()
                    .map_err(|_| SatError("invalid SAT model literal".into()))?;
                if lit > 0 {
                    selected.insert(lit);
                }
            }
        }
        let mut witness = Vec::new();
        for row in &self.choices {
            let mut matching = row
                .iter()
                .enumerate()
                .filter(|(_, id)| selected.contains(*id));
            let (action, _) = matching
                .next()
                .ok_or_else(|| SatError("missing SAT model action".into()))?;
            if matching.next().is_some() {
                return Err(SatError("ambiguous SAT model action".into()));
            }
            if let Some(step) = &self.actions[action] {
                witness.push(step.clone());
            }
        }
        Ok(witness)
    }
}

#[derive(Default)]
struct Formula {
    vars: i32,
    clauses: usize,
    body: String,
}

impl Formula {
    fn vars(&mut self, n: usize) -> Vec<i32> {
        (0..n)
            .map(|_| {
                self.vars += 1;
                self.vars
            })
            .collect()
    }
    fn clause(&mut self, literals: &[i32]) {
        for lit in literals {
            write!(self.body, "{lit} ").unwrap();
        }
        self.body.push_str("0\n");
        self.clauses += 1;
    }
    fn one_of(&mut self, row: &[i32]) {
        self.clause(row);
        for (i, &a) in row.iter().enumerate() {
            for &b in &row[..i] {
                self.clause(&[-a, -b]);
            }
        }
    }
    fn value(&mut self, guard: Option<i32>, slot: &[i32], value: usize) {
        for (bit, &v) in slot.iter().enumerate() {
            let lit = if value & (1 << bit) != 0 { v } else { -v };
            if let Some(g) = guard {
                self.clause(&[-g, lit]);
            } else {
                self.clause(&[lit]);
            }
        }
    }
    fn nonempty(&mut self, guard: i32, slot: &[i32], empty: usize) {
        let mut clause = vec![-guard];
        for (bit, &v) in slot.iter().enumerate() {
            clause.push(if empty & (1 << bit) == 0 { v } else { -v });
        }
        self.clause(&clause);
    }
    fn copy(&mut self, guard: i32, from: &[i32], to: &[i32]) {
        for (&a, &b) in from.iter().zip(to) {
            self.clause(&[-guard, -a, b]);
            self.clause(&[-guard, a, -b]);
        }
    }
}

struct Frame {
    slots: Vec<Vec<i32>>,
    done: Vec<i32>,
}

impl Frame {
    fn new(f: &mut Formula, depth: usize, bits: usize, nodes: usize) -> Self {
        Self {
            slots: (0..depth).map(|_| f.vars(bits)).collect(),
            done: f.vars(nodes),
        }
    }
}

// Each output slot either copies a previous slot or receives a constant symbol.
enum Slot {
    Copy(usize),
    Value(usize),
}

fn transition(
    f: &mut Formula,
    graph: &IRGraph,
    pre: &Frame,
    post: &Frame,
    step: Option<&Step>,
    act: i32,
) {
    let d = pre.slots.len();
    let empty = graph.nodes.len();
    let mut pops = 0;
    let mut push = None;
    match step {
        Some(Step::Dup(k)) => {
            f.nonempty(act, &pre.slots[k - 1], empty);
            push = Some(Slot::Copy(k - 1));
        }
        Some(Step::Swap(k)) => f.nonempty(act, &pre.slots[*k], empty),
        Some(Step::Pop) => {
            f.nonempty(act, &pre.slots[0], empty);
            pops = 1;
        }
        Some(Step::Comp(id, variant)) => {
            let node = &graph.nodes[*id];
            pops = node.operands.len();
            if pops > d || (node.produces_value && d == 0) {
                f.clause(&[-act]);
                return;
            }
            f.clause(&[-act, -pre.done[*id]]);
            for &req in &node.post {
                f.clause(&[-act, pre.done[req]]);
            }
            for (i, slot) in pre.slots[..pops].iter().enumerate() {
                let index = if *variant {
                    graph.variants[*id].as_ref().unwrap()[i]
                } else {
                    i
                };
                f.value(Some(act), slot, node.operands[index]);
            }
            if node.produces_value {
                push = Some(Slot::Value(*id));
            }
        }
        None => {}
    }
    if push.is_some() && pops == 0 {
        f.value(Some(act), &pre.slots[d - 1], empty);
    }
    for (i, slot) in post.slots.iter().enumerate() {
        let source = match (step, &push) {
            (Some(Step::Swap(k)), _) if i == 0 => Slot::Copy(*k),
            (Some(Step::Swap(k)), _) if i == *k => Slot::Copy(0),
            (_, Some(Slot::Copy(j))) if i == 0 => Slot::Copy(*j),
            (_, Some(Slot::Value(v))) if i == 0 => Slot::Value(*v),
            _ => Slot::Copy(i + pops - usize::from(push.is_some())),
        };
        match source {
            Slot::Copy(j) if j < d => f.copy(act, &pre.slots[j], slot),
            Slot::Copy(_) => f.value(Some(act), slot, empty),
            Slot::Value(v) => f.value(Some(act), slot, v),
        }
    }
}

pub fn encode_swap_bound(
    g: &IRGraph,
    depth: usize,
    swap_cap: u32,
) -> Result<SwapCnf, EncodingError> {
    validate_graph(g).map_err(|e| SatError(e.to_string()))?;
    if g.input_ids.len().max(g.output_ids.len()) > depth {
        return Err(SatError("stack interface exceeds SAT depth".into()));
    }
    let n = g.nodes.len();
    let cap = swap_cap as usize;
    let h = complete_horizon(n - g.input_ids.len(), swap_cap, depth)?;
    let bits = ((usize::BITS - n.leading_zeros()) as usize).max(1);
    let mut actions = vec![None]; // Action 0 is suffix padding.
    if depth > 0 {
        actions.push(Some(Step::Pop));
    }
    actions.extend((1..=depth.min(16)).map(|k| Some(Step::Dup(k))));
    if cap > 0 {
        actions.extend((1..=depth.saturating_sub(1).min(16)).map(|k| Some(Step::Swap(k))));
    }
    let inputs: HashSet<_> = g.input_ids.iter().copied().collect();
    for (id, variant) in g.variants.iter().enumerate() {
        if !inputs.contains(&id) {
            actions.push(Some(Step::Comp(id, false)));
            if variant.is_some() {
                actions.push(Some(Step::Comp(id, true)));
            }
        }
    }
    let a = actions.len();
    let deps = g
        .nodes
        .iter()
        .map(|node| node.post.len())
        .max()
        .unwrap_or(0);
    let row_cost = depth
        .saturating_mul(bits)
        .saturating_mul(3)
        .saturating_add(deps)
        .saturating_add(bits)
        .saturating_add(a)
        .saturating_add(10);
    let estimate = a
        .saturating_mul(row_cost)
        .saturating_add(n.saturating_mul(5))
        .saturating_add(cap.saturating_mul(4))
        .saturating_mul(h.saturating_add(1));
    if estimate > CLAUSE_BUDGET {
        return Err(SatError(format!(
            "SAT encoding estimate {estimate} exceeds {CLAUSE_BUDGET} clause budget"
        )));
    }

    let mut f = Formula::default();
    let mut pre = Frame::new(&mut f, depth, bits, n);
    for (i, slot) in pre.slots.iter().enumerate() {
        f.value(
            None,
            slot,
            g.input_ids.iter().rev().nth(i).copied().unwrap_or(n),
        );
    }
    for (id, &v) in pre.done.iter().enumerate() {
        f.clause(&[if inputs.contains(&id) { v } else { -v }]);
    }
    let mut choices: Vec<Vec<i32>> = Vec::with_capacity(h);
    let mut counts = Vec::<i32>::new();
    for _ in 0..h {
        let row = f.vars(a);
        f.one_of(&row);
        if let Some(prev) = choices.last() {
            f.clause(&[-prev[0], row[0]]);
            // Removing an adjacent DUP/POP leaves the entire stack and done bits unchanged.
            if let Some(pop) = actions.iter().position(|a| a == &Some(Step::Pop)) {
                for (action, &lit) in actions.iter().zip(prev) {
                    if matches!(action, Some(Step::Dup(_))) {
                        f.clause(&[-lit, -row[pop]]);
                    }
                }
            }
        }
        let post = Frame::new(&mut f, depth, bits, n);
        let mut computes = vec![Vec::new(); n];
        let mut swaps = Vec::new();
        for (action, &lit) in actions.iter().zip(&row) {
            transition(&mut f, g, &pre, &post, action.as_ref(), lit);
            match action {
                Some(Step::Comp(id, _)) => computes[*id].push(lit),
                Some(Step::Swap(_)) => swaps.push(lit),
                _ => {}
            }
        }
        for (id, acts) in computes.iter_mut().enumerate() {
            let (before, after) = (pre.done[id], post.done[id]);
            f.clause(&[-before, after]);
            for &act in acts.iter() {
                f.clause(&[-act, after]);
            }
            acts.extend([before, -after]);
            f.clause(acts);
        }
        // counts[i] is forced once at least i+1 swaps have occurred.
        if !swaps.is_empty() {
            let swap = f.vars(1)[0];
            for act in swaps {
                f.clause(&[-act, swap]);
            }
            let next = f.vars(cap);
            f.clause(&[-swap, next[0]]);
            for (i, prev) in counts.iter().enumerate() {
                f.clause(&[-prev, next[i]]);
                if i + 1 < cap {
                    f.clause(&[-prev, -swap, next[i + 1]]);
                } else {
                    f.clause(&[-prev, -swap]);
                }
            }
            counts = next;
        }
        pre = post;
        choices.push(row);
    }
    for (i, slot) in pre.slots.iter().enumerate() {
        f.value(None, slot, g.output_ids.get(i).copied().unwrap_or(n));
    }
    for v in pre.done {
        f.clause(&[v]);
    }
    let mut dimacs = format!(
        "c {ENCODING_VERSION} depth={depth} swaps={swap_cap} horizon={h}\nc {g:?}\np cnf {} {}\n",
        f.vars, f.clauses
    );
    dimacs.push_str(&f.body);
    Ok(SwapCnf {
        dimacs,
        actions,
        choices,
    })
}

#[derive(Debug)]
pub struct SatSearch {
    pub witness: Vec<Step>,
    pub optimal: bool,
    pub lower_bound: u32,
    pub reason: Option<String>,
}

/// A uniquely named scratch directory, removed with its contents on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(dir: &Path) -> Result<Self, SatError> {
        static ID: AtomicUsize = AtomicUsize::new(0);
        fs::create_dir_all(dir)?;
        loop {
            let path = dir.join(format!(
                ".sat-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn replay(g: &IRGraph, depth: usize, witness: &[Step]) -> Result<u32, SatError> {
    verify_swap_witness(g, depth, witness)
        .map_err(|e| SatError(format!("invalid swap witness: {e}")))
}

fn solver_status(code: Option<i32>, stdout: &str) -> Result<bool, SatError> {
    let statuses: Vec<_> = stdout.lines().filter(|s| s.starts_with("s ")).collect();
    match (code, statuses.as_slice()) {
        (Some(10), ["s SATISFIABLE"]) => Ok(true),
        (Some(20), ["s UNSATISFIABLE"]) => Ok(false),
        _ => Err(SatError(format!(
            "CaDiCaL returned {code:?}, status {statuses:?}"
        ))),
    }
}

// CaDiCaL can emit deletions after deriving the empty clause. Publish only the
// derivation through the contradiction so every proper truncation is detectable.
fn proof_end(path: &Path) -> Result<u64, SatError> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > PROOF_BYTE_BUDGET {
        return Err(SatError("DRAT proof exceeds file budget".into()));
    }
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut bytes = 0;
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 || !line.ends_with('\n') {
            return Err(SatError("incomplete DRAT proof".into()));
        }
        bytes += n as u64;
        if line == "0\n" {
            return Ok(bytes);
        }
        let mut literals = line.split_ascii_whitespace().peekable();
        if literals.peek() == Some(&"d") {
            literals.next();
        }
        let mut ended = false;
        for token in literals {
            let lit: i32 = token
                .parse()
                .map_err(|_| SatError("malformed DRAT literal".into()))?;
            if ended || lit.unsigned_abs() > 10_000_000 {
                return Err(SatError("invalid DRAT clause".into()));
            }
            ended = lit == 0;
        }
        if !ended {
            return Err(SatError("unterminated DRAT clause".into()));
        }
    }
}

fn check_drat(cnf: &Path, drat: &Path) -> Result<(), SatError> {
    if proof_end(drat)? != fs::metadata(drat)?.len() {
        return Err(SatError("unexpected data after DRAT contradiction".into()));
    }
    let check = Command::new("drat-trim")
        .arg(cnf)
        .arg(drat)
        .args(["-t", "30"])
        .output()
        .map_err(|e| SatError(format!("could not run drat-trim: {e}")))?;
    if !check.status.success()
        || !String::from_utf8_lossy(&check.stdout)
            .lines()
            .any(|s| s.trim() == "s VERIFIED")
    {
        return Err(SatError(format!(
            "drat-trim did not verify the proof ({})",
            check.status
        )));
    }
    Ok(())
}

enum Query {
    Better(Vec<Step>),
    Proven,
}

fn solve(g: &IRGraph, depth: usize, cap: u32, artifact_dir: &Path) -> Result<Query, SatError> {
    let encoding = encode_swap_bound(g, depth, cap)?;
    let scratch = Scratch::new(artifact_dir)?;
    let cnf = scratch.0.join("lower.cnf");
    let drat = scratch.0.join("lower.drat");
    fs::write(&cnf, &encoding.dimacs)?;
    let result = Command::new("cadical")
        .args(["-q", "--no-binary", "-t", "30"])
        .arg(&cnf)
        .arg(&drat)
        .output()
        .map_err(|e| SatError(format!("could not run cadical: {e}")))?;
    let stdout = String::from_utf8_lossy(&result.stdout);
    if solver_status(result.status.code(), &stdout)? {
        let steps = encoding.decode(&stdout)?;
        if replay(g, depth, &steps)? > cap {
            return Err(SatError("SAT model exceeds swap cap".into()));
        }
        return Ok(Query::Better(steps));
    }
    let end = proof_end(&drat)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&drat)?
        .set_len(end)?;
    check_drat(&cnf, &drat)?;
    fs::rename(cnf, artifact_dir.join("lower.cnf"))?;
    fs::rename(drat, artifact_dir.join("lower.drat"))?;
    Ok(Query::Proven)
}

pub fn prove_min_swaps_sat(
    graph: &IRGraph,
    depth: usize,
    witness: &[Step],
    artifact_dir: &Path,
) -> Result<SatSearch, SatError> {
    let mut cost = replay(graph, depth, witness)?;
    let mut witness = witness.to_vec();
    while cost > 0 {
        match solve(graph, depth, cost - 1, artifact_dir) {
            Ok(Query::Proven) => break,
            Ok(Query::Better(steps)) => {
                cost = replay(graph, depth, &steps)?;
                witness = steps;
            }
            Err(error) => {
                return Ok(SatSearch {
                    witness,
                    optimal: false,
                    lower_bound: 0,
                    reason: Some(error.to_string()),
                })
            }
        }
    }
    Ok(SatSearch {
        witness,
        optimal: true,
        lower_bound: cost,
        reason: None,
    })
}

pub fn verify_sat_proof(
    graph: &IRGraph,
    depth: usize,
    witness: &[Step],
    artifact_dir: &Path,
) -> Result<(), SatError> {
    let cost = replay(graph, depth, witness)?;
    if cost == 0 {
        return Ok(());
    }
    let expected = encode_swap_bound(graph, depth, cost - 1)?;
    let cnf = artifact_dir.join("lower.cnf");
    let mut input = fs::File::open(&cnf)?;
    if input.metadata()?.len() != expected.dimacs.len() as u64 {
        return Err(SatError(
            "stored CNF differs from reconstructed query".into(),
        ));
    }
    let mut bytes = [0; 8192];
    for chunk in expected.dimacs.as_bytes().chunks(bytes.len()) {
        input.read_exact(&mut bytes[..chunk.len()])?;
        if chunk != &bytes[..chunk.len()] {
            return Err(SatError(
                "stored CNF differs from reconstructed query".into(),
            ));
        }
    }
    // Pass the reconstructed bytes to the checker even if another process replaces
    // the published CNF between comparison and verification.
    let scratch = Scratch::new(&std::env::temp_dir())?;
    let rebuilt = scratch.0.join("lower.cnf");
    fs::write(&rebuilt, expected.dimacs)?;
    check_drat(&rebuilt, &artifact_dir.join("lower.drat"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inconclusive_solver_status_never_certifies() {
        for code in [Some(0), Some(10), Some(20), None] {
            assert!(solver_status(code, "s UNKNOWN\n").is_err());
        }
        assert!(solver_status(Some(20), "").is_err());
        assert!(solver_status(Some(0), "s UNSATISFIABLE\n").is_err());
        assert!(solver_status(Some(20), "s SATISFIABLE\n").is_err());
    }
}
