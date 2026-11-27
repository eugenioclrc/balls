use std::{
    collections::{HashMap, VecDeque},
    fmt,
    rc::Rc,
};

use super::{ir::IRGraph, Step};

pub mod certificate;
pub mod sat;

pub use certificate::{verify_oracle_certificate, OracleCertificate};

#[derive(Debug, PartialEq, Eq)]
pub enum WitnessError {
    InvalidGraph(&'static str),
    EndpointTooDeep { required: usize, limit: usize },
    IllegalStep { index: usize, step: Step },
    IncorrectFinalState,
    CostOverflow,
}

impl fmt::Display for WitnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGraph(reason) => write!(f, "invalid IR: {reason}"),
            Self::EndpointTooDeep { required, limit } => {
                write!(
                    f,
                    "interface requires stack depth {required} at limit {limit}"
                )
            }
            Self::IllegalStep { index, step } => {
                write!(f, "illegal witness step {index}: {step:?}")
            }
            Self::IncorrectFinalState => {
                write!(f, "witness does not reach the required final state")
            }
            Self::CostOverflow => write!(f, "swap count exceeds u32"),
        }
    }
}

impl std::error::Error for WitnessError {}

fn validate_graph(graph: &IRGraph) -> Result<(), WitnessError> {
    let value_node = |id: usize| graph.nodes.get(id).is_some_and(|node| node.produces_value);
    if graph.variants.len() != graph.nodes.len()
        || !graph
            .input_ids
            .iter()
            .chain(&graph.output_ids)
            .copied()
            .all(value_node)
    {
        return Err(WitnessError::InvalidGraph(
            "invalid interfaces or variant count",
        ));
    }
    let mut inputs = vec![false; graph.nodes.len()];
    for &id in &graph.input_ids {
        let node = &graph.nodes[id];
        if inputs[id]
            || !node.operands.is_empty()
            || !node.post.is_empty()
            || graph.variants[id].is_some()
        {
            return Err(WitnessError::InvalidGraph("invalid input node"));
        }
        inputs[id] = true;
    }
    for (node, variant) in graph.nodes.iter().zip(&graph.variants) {
        if !node.operands.iter().copied().all(value_node)
            || node.post.iter().any(|&id| id >= graph.nodes.len())
        {
            return Err(WitnessError::InvalidGraph("invalid dependency node"));
        }
        if let Some(indices) = variant {
            let mut seen = vec![false; node.operands.len()];
            if indices.len() != seen.len() {
                return Err(WitnessError::InvalidGraph("incorrect variant arity"));
            }
            for &index in indices {
                let Some(false) = seen.get(index) else {
                    return Err(WitnessError::InvalidGraph("invalid variant permutation"));
                };
                seen[index] = true;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct State {
    stack: Vec<usize>,
    done: Vec<bool>,
}

impl State {
    fn initial(graph: &IRGraph) -> Self {
        let mut done = vec![false; graph.nodes.len()];
        for &id in &graph.input_ids {
            done[id] = true;
        }
        Self {
            stack: graph.input_ids.clone(),
            done,
        }
    }

    fn is_goal(&self, graph: &IRGraph) -> bool {
        self.stack.len() == graph.output_ids.len()
            && self.stack.iter().rev().eq(&graph.output_ids)
            && self.done.iter().all(|&done| done)
    }

    fn apply_step(&self, graph: &IRGraph, depth: usize, step: &Step) -> Option<Self> {
        let len = self.stack.len();
        let mut next;
        match *step {
            Step::Swap(index) if (1..=16).contains(&index) && index < len => {
                next = self.clone();
                next.stack.swap(len - 1, len - 1 - index);
            }
            Step::Dup(index) if (1..=16).contains(&index) && index <= len && len < depth => {
                next = self.clone();
                next.stack.push(self.stack[len - index]);
            }
            Step::Pop if len > 0 => {
                next = self.clone();
                next.stack.pop();
            }
            Step::Comp(id, use_variant) => {
                let node = graph.nodes.get(id)?;
                if self.done[id]
                    || node
                        .post
                        .iter()
                        .any(|&prerequisite| !self.done[prerequisite])
                {
                    return None;
                }

                let variant = if use_variant {
                    Some(graph.variants[id].as_ref()?)
                } else {
                    None
                };
                let remaining = len.checked_sub(node.operands.len())?;
                if remaining + usize::from(node.produces_value) > depth {
                    return None;
                }
                for (position, &value) in self.stack[remaining..].iter().rev().enumerate() {
                    let operand = variant.map_or(position, |permutation| permutation[position]);
                    if value != node.operands[operand] {
                        return None;
                    }
                }

                next = self.clone();
                next.stack.truncate(remaining);
                if node.produces_value {
                    next.stack.push(id);
                }
                next.done[id] = true;
            }
            _ => return None,
        }
        Some(next)
    }

    fn successors<'a>(
        &'a self,
        graph: &'a IRGraph,
        depth: usize,
    ) -> impl Iterator<Item = (Step, State)> + 'a {
        let swaps = (1..=self.stack.len().saturating_sub(1).min(16)).map(Step::Swap);
        let dups = (1..=self.stack.len().min(16)).map(Step::Dup);
        let comps = self
            .done
            .iter()
            .enumerate()
            .filter(|&(_, done)| !done)
            .flat_map(|(id, _)| {
                std::iter::once(Step::Comp(id, false))
                    .chain(graph.variants[id].as_ref().map(|_| Step::Comp(id, true)))
            });
        swaps
            .chain(dups)
            .chain([Step::Pop])
            .chain(comps)
            .filter_map(move |step| {
                self.apply_step(graph, depth, &step)
                    .map(|state| (step, state))
            })
    }
}

/// Replays every step in forward order and returns the witness's SWAP count.
pub fn verify_swap_witness(
    graph: &IRGraph,
    depth: usize,
    steps: &[Step],
) -> Result<u32, WitnessError> {
    validate_graph(graph)?;
    let required = graph.input_ids.len().max(graph.output_ids.len());
    if required > depth {
        return Err(WitnessError::EndpointTooDeep {
            required,
            limit: depth,
        });
    }

    let mut state = State::initial(graph);
    let mut cost = 0u32;
    for (index, step) in steps.iter().enumerate() {
        state = state
            .apply_step(graph, depth, step)
            .ok_or_else(|| WitnessError::IllegalStep {
                index,
                step: step.clone(),
            })?;
        cost = cost
            .checked_add(step.cost())
            .ok_or(WitnessError::CostOverflow)?;
    }
    if !state.is_goal(graph) {
        return Err(WitnessError::IncorrectFinalState);
    }
    Ok(cost)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProofStatus {
    Optimal,
    Unproven,
    Infeasible,
}

#[derive(Debug)]
pub struct SwapSearch {
    pub status: ProofStatus,
    pub witness: Option<Vec<Step>>,
    pub lower_bound: u32,
    pub upper_bound: Option<u32>,
    /// Distinct states retained by the traversal, including the initial state when admitted.
    pub states: usize,
    pub certificate: Option<OracleCertificate>,
}

struct Entry {
    state: Rc<State>,
    cost: u32,
    predecessor: Option<(usize, Step)>,
}

fn witness_with_step(entries: &[Entry], mut id: usize, step: Step) -> Vec<Step> {
    let mut steps = vec![step];
    while let Some((parent, step)) = &entries[id].predecessor {
        steps.push(step.clone());
        id = *parent;
    }
    steps.reverse();
    steps
}

/// Searches for the minimum SWAP count without retaining an exportable closure.
pub fn prove_min_swaps(
    graph: &IRGraph,
    depth: usize,
    max_states: usize,
    incumbent: Option<&[Step]>,
) -> Result<SwapSearch, WitnessError> {
    search(graph, depth, max_states, incumbent, false)
}

/// Searches for the minimum SWAP count and includes a closure for a proved optimum.
pub fn prove_min_swaps_with_certificate(
    graph: &IRGraph,
    depth: usize,
    max_states: usize,
    incumbent: Option<&[Step]>,
) -> Result<SwapSearch, WitnessError> {
    search(graph, depth, max_states, incumbent, true)
}

fn search(
    graph: &IRGraph,
    depth: usize,
    max_states: usize,
    incumbent: Option<&[Step]>,
    export_certificate: bool,
) -> Result<SwapSearch, WitnessError> {
    validate_graph(graph)?;
    let mut best = incumbent
        .map(|steps| verify_swap_witness(graph, depth, steps).map(|cost| (steps.to_vec(), cost)))
        .transpose()?;

    if graph.input_ids.len().max(graph.output_ids.len()) > depth {
        return Ok(SwapSearch {
            status: ProofStatus::Infeasible,
            witness: None,
            lower_bound: 0,
            upper_bound: None,
            states: 0,
            certificate: None,
        });
    }

    let initial = Rc::new(State::initial(graph));
    if initial.is_goal(graph) {
        best = Some((vec![], verify_swap_witness(graph, depth, &[])?));
    }

    let mut entries = Vec::new();
    let mut state_ids = HashMap::new();
    let mut frontier = VecDeque::new();
    if max_states > 0 {
        state_ids.insert(Rc::clone(&initial), 0);
        entries.push(Entry {
            state: initial,
            cost: 0,
            predecessor: None,
        });
        frontier.push_back((0, 0));
    }

    let mut cutoff = (max_states == 0).then_some(0);
    // The deque settles lower costs before each non-stale entry, even on a partial expansion.
    'search: while let Some((id, cost)) = frontier.pop_front() {
        let entry = &entries[id];
        if entry.cost != cost {
            continue;
        }
        if best.as_ref().is_some_and(|&(_, upper)| cost >= upper) {
            break;
        }

        let state = Rc::clone(&entry.state);
        for (step, next) in state.successors(graph, depth) {
            let next_cost = cost
                .checked_add(step.cost())
                .ok_or(WitnessError::CostOverflow)?;
            if best.as_ref().is_some_and(|&(_, upper)| next_cost >= upper) {
                continue;
            }

            if next.is_goal(graph) {
                let steps = witness_with_step(&entries, id, step);
                let verified_cost = verify_swap_witness(graph, depth, &steps)?;
                debug_assert_eq!(verified_cost, next_cost);
                best = Some((steps, verified_cost));
                if verified_cost == cost {
                    break 'search;
                }
                continue;
            }

            let next_id = if let Some(&next_id) = state_ids.get(&next) {
                let entry = &mut entries[next_id];
                if next_cost >= entry.cost {
                    continue;
                }
                entry.cost = next_cost;
                entry.predecessor = Some((id, step));
                next_id
            } else {
                if entries.len() == max_states {
                    cutoff = Some(cost);
                    break 'search;
                }
                let next_id = entries.len();
                let state = Rc::new(next);
                state_ids.insert(Rc::clone(&state), next_id);
                entries.push(Entry {
                    state,
                    cost: next_cost,
                    predecessor: Some((id, step)),
                });
                next_id
            };

            if next_cost == cost {
                frontier.push_front((next_id, next_cost));
            } else {
                frontier.push_back((next_id, next_cost));
            }
        }
    }

    let (witness, upper_bound) =
        best.map_or((None, None), |(steps, cost)| (Some(steps), Some(cost)));
    let (status, lower_bound) = match (cutoff, upper_bound) {
        (Some(lower), Some(upper)) if lower >= upper => (ProofStatus::Optimal, upper),
        (Some(lower), _) => (ProofStatus::Unproven, lower),
        (None, Some(upper)) => (ProofStatus::Optimal, upper),
        (None, None) => (ProofStatus::Infeasible, 0),
    };
    let states = entries.len();
    let certificate = if export_certificate && status == ProofStatus::Optimal {
        let closure = entries
            .iter()
            .filter(|entry| entry.cost < lower_bound)
            .map(|entry| ((*entry.state).clone(), entry.cost))
            .collect();
        Some(OracleCertificate::new(graph, depth, lower_bound, closure))
    } else {
        None
    };
    Ok(SwapSearch {
        status,
        witness,
        lower_bound,
        upper_bound,
        states,
        certificate,
    })
}
