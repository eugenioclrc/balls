use balls::scheduling::exact::sat::{
    complete_horizon, encode_swap_bound, prove_min_swaps_sat, verify_sat_proof,
};
use balls::scheduling::exact::{prove_min_swaps, verify_swap_witness, ProofStatus};
use balls::scheduling::ir::{CompNode, IRGraph};
use balls::scheduling::Step;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "balls-exact-sat-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn graph(inputs: usize, output: &[usize], ops: Vec<CompNode>) -> IRGraph {
    let mut nodes = vec![CompNode::lone(true); inputs];
    nodes.extend(ops);
    IRGraph {
        input_ids: (0..inputs).rev().collect(),
        output_ids: output.to_vec(),
        variants: vec![None; nodes.len()],
        nodes,
    }
}

fn examples() -> [(IRGraph, usize, Vec<Step>); 2] {
    [
        (
            graph(3, &[1], vec![]),
            3,
            vec![Step::Pop, Step::Dup(1), Step::Swap(2), Step::Pop, Step::Pop],
        ),
        (
            graph(
                5,
                &[4, 3, 2],
                vec![CompNode::new(false, vec![0, 1], vec![])],
            ),
            5,
            vec![Step::Comp(5, false), Step::Swap(2)],
        ),
    ]
}

#[test]
fn complete_horizon_covers_zero_cost_stack_moves() {
    assert_eq!(complete_horizon(0, 0, 3).unwrap(), 6);
    assert_eq!(complete_horizon(1, 0, 5).unwrap(), 21);
    assert!(complete_horizon(usize::MAX, 1, 0).is_err());
    assert!(complete_horizon(0, 0, usize::MAX).is_err());
    assert!(encode_swap_bound(&examples()[0].0, usize::MAX / 8, 0).is_err());
}

#[test]
fn zero_swap_certificate_requires_only_replay() {
    let g = graph(1, &[0, 0], vec![]);
    let dir = Temp::new();
    let result = prove_min_swaps_sat(&g, 2, &[Step::Dup(1)], &dir.0).unwrap();
    assert!(result.optimal);
    verify_sat_proof(&g, 2, &result.witness, &dir.0).unwrap();
    assert!(verify_sat_proof(&g, 1, &result.witness, &dir.0).is_err());
}

#[test]
fn oversized_encoding_returns_valid_incumbent_unproven() {
    let (g, _, witness) = examples().into_iter().next().unwrap();
    let dir = Temp::new();
    let result = prove_min_swaps_sat(&g, 1024, &witness, &dir.0).unwrap();
    assert!(!result.optimal);
    assert_eq!(result.lower_bound, 0);
    assert!(result.reason.unwrap().contains("budget"));
    assert_eq!(verify_swap_witness(&g, 1024, &result.witness).unwrap(), 1);
}

fn sat_witness(g: &IRGraph, depth: usize, cost: u32) -> Vec<Step> {
    let cnf = encode_swap_bound(g, depth, cost).unwrap();
    let dir = Temp::new();
    let path = dir.0.join("query.cnf");
    fs::write(&path, &cnf.dimacs).unwrap();
    let output = Command::new("cadical")
        .args(["-t", "30"])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(10),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let witness = cnf
        .decode(&String::from_utf8(output.stdout).unwrap())
        .unwrap();
    assert_eq!(verify_swap_witness(g, depth, &witness).unwrap(), cost);
    witness
}

#[test]
#[ignore = "requires cadical and drat-trim on PATH"]
fn sat_proves_one_swap_and_checks_artifacts() {
    for (g, depth, seed) in examples() {
        sat_witness(&g, depth, 1);
        let dir = Temp::new();
        let mut expensive_seed = vec![Step::Swap(1), Step::Swap(1)];
        expensive_seed.extend(seed);
        let result = prove_min_swaps_sat(&g, depth, &expensive_seed, &dir.0).unwrap();
        assert!(result.optimal, "{:?}", result.reason);
        assert_eq!(result.lower_bound, 1);
        verify_sat_proof(&g, depth, &result.witness, &dir.0).unwrap();
        assert!(verify_sat_proof(&g, depth + 1, &result.witness, &dir.0).is_err());
        assert!(verify_sat_proof(&g, depth, &expensive_seed, &dir.0).is_err());
        let path = dir.0.join("lower.cnf");
        let original = fs::read(&path).unwrap();
        fs::write(
            &path,
            encode_swap_bound(&graph(1, &[], vec![]), 1, 0)
                .unwrap()
                .dimacs,
        )
        .unwrap();
        assert!(verify_sat_proof(&g, depth, &result.witness, &dir.0).is_err());
        fs::write(path, original).unwrap();
        let proof = dir.0.join("lower.drat");
        let text = fs::read_to_string(&proof).unwrap();
        fs::remove_file(&proof).unwrap();
        assert!(verify_sat_proof(&g, depth, &result.witness, &dir.0).is_err());
        fs::write(&proof, &text[..text.len() - 1]).unwrap();
        assert!(verify_sat_proof(&g, depth, &result.witness, &dir.0).is_err());
        let end = text.lines().position(|l| l.trim() == "0").unwrap();
        fs::write(
            &proof,
            text.lines().take(end).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        assert!(verify_sat_proof(&g, depth, &result.witness, &dir.0).is_err());
        fs::write(&proof, b"1234567 0\n0\n").unwrap();
        assert!(verify_sat_proof(&g, depth, &result.witness, &dir.0).is_err());
    }
}

#[test]
#[ignore = "requires cadical and drat-trim on PATH"]
fn sat_matches_oracle_on_small_graphs() {
    let ordered = graph(2, &[2], vec![CompNode::new(true, vec![1, 0], vec![])]);
    let mut variant = ordered.clone();
    variant.variants[2] = Some(vec![1, 0]);
    let effects = graph(
        2,
        &[],
        vec![
            CompNode::new(false, vec![1], vec![]),
            CompNode::new(false, vec![0], vec![2]),
            CompNode::new(false, vec![], vec![3]),
        ],
    );
    let mut cases = vec![
        (graph(0, &[], vec![]), 0),
        (graph(1, &[0, 0], vec![]), 2),
        (ordered, 2),
        (variant, 2),
        (effects, 2),
    ];
    for a in 0..3 {
        for b in 0..3 {
            cases.push((graph(3, &[a, b], vec![]), 4));
        }
    }
    for (g, depth) in cases {
        let oracle = prove_min_swaps(&g, depth, 100_000, None).unwrap();
        assert_eq!(oracle.status, ProofStatus::Optimal);
        let optimal = oracle.upper_bound.unwrap();
        let witness = sat_witness(&g, depth, optimal);
        let dir = Temp::new();
        let sat = prove_min_swaps_sat(&g, depth, &witness, &dir.0).unwrap();
        assert!(sat.optimal, "{:?}", sat.reason);
        assert_eq!(sat.lower_bound, optimal);
        verify_sat_proof(&g, depth, &sat.witness, &dir.0).unwrap();
    }
}
