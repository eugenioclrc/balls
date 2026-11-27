use super::actions::get_actions;
use crate::scheduling::ir::IRGraph;
use crate::scheduling::{BackwardsMachine, ScheduleInfo, Step};
use crate::CommaSeparatable;
use crate::TimeDelta;
use std::collections::{BinaryHeap, HashMap};
use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct SchedulingTracker {
    start: Instant,
    total_time: f64,
    final_cost: u32,
    total_explored: usize,
    total_collisions: usize,
    capacity_estimation: (usize, usize),
}

impl SchedulingTracker {
    pub fn record_end(&mut self, final_cost: u32, capacity_estimate: usize, final_capacity: usize) {
        self.total_time = self.start.elapsed().as_secs_f64();
        self.final_cost = final_cost;
        self.capacity_estimation = (capacity_estimate, final_capacity);
    }

    pub fn report(&self, indent: usize) {
        let indent = " ".repeat(indent);
        eprintln!(
            "{}Scheduling: {}",
            indent,
            self.total_time.humanize_seconds()
        );
        eprintln!(
            "{}explored: {} ({} / s)",
            indent,
            self.total_explored.comma_sep(),
            ((self.total_explored as f64 / self.total_time).round() as usize).comma_sep()
        );
        eprintln!("{}cost (total SWAPs): {}", indent, self.final_cost);
        let (capacity_estimate, final_capacity) = self.capacity_estimation;
        if capacity_estimate == 0 {
            eprintln!(
                "{}Final explored capacity (estimated 0): {}",
                indent,
                final_capacity.comma_sep()
            );
        } else {
            let off_factor = capacity_estimate as f64 / final_capacity as f64;
            let (is_pos, fmt_factor) = off_factor.humanize_factor();
            if is_pos {
                eprintln!(
                    "{}Overestimated explored nodes by: {} (est: {} vs. final: {})",
                    indent,
                    fmt_factor,
                    capacity_estimate.comma_sep(),
                    final_capacity.comma_sep()
                );
            } else {
                eprintln!(
                    "{}Underestimated explored nodes by: {} (est: {} vs. final: {})",
                    indent,
                    fmt_factor,
                    capacity_estimate.comma_sep(),
                    final_capacity.comma_sep()
                );
            }
        }
        eprintln!(
            "{}Overwritten explored: {} ({:.2}%)",
            indent,
            self.total_collisions.comma_sep(),
            self.total_collisions as f32 / final_capacity as f32 * 100.0
        );
    }
}

impl Default for SchedulingTracker {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            total_time: 0.0,
            final_cost: 0,
            total_explored: 0,
            total_collisions: 0,
            capacity_estimation: (0, 0),
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ScheduleNode {
    pub state: BackwardsMachine,
    /// Real, known cost.
    pub cost: u32,
    /// Total cost (including heuristic).
    pub score: u32,
    pub at_end: bool,
    /// Lower is popped first among nodes with equal score and cost.
    pub tie_break: u32,
}

impl Ord for ScheduleNode {
    /// Reverse compare (Greater means better i.e. score), makes use with
    /// `std::collections::BinaryHeap`'s max heap into a "min heap".
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Make sure lowest score lands up top.
        other
            .score
            .cmp(&self.score)
            // Prioritize done solutions if scores are identical
            .then(self.at_end.cmp(&other.at_end))
            // Otherwise choose node with longer actual distance (cost), makes sure we're
            // prioritizing solutions that are *closest* to the solution according to the
            // heuristic.
            .then(self.cost.cmp(&other.cost))
            .then(other.tie_break.cmp(&self.tie_break))
    }
}

impl PartialOrd for ScheduleNode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone)]
pub struct Explored {
    came_from: u64,
    steps: Vec<Step>,
    cost: u32,
}

type ExploredMap = HashMap<u64, Explored, BuildHasherDefault<NoopHasher>>;
type ScheduleQueue = BinaryHeap<ScheduleNode>;
const MAX_INITIAL_CAPACITY: usize = 4096;

fn hash_one_off<T: Hash>(value: &T) -> u64 {
    let mut hashooor = ahash::AHasher::default();
    value.hash(&mut hashooor);
    hashooor.finish()
}

#[derive(Clone, Debug, Default)]
struct NoopHasher(u64);

impl Hasher for NoopHasher {
    fn write(&mut self, _bytes: &[u8]) {
        todo!()
    }

    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScheduleError {
    EndpointTooDeep { required: usize, limit: usize },
    NoSchedule { limit: usize },
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EndpointTooDeep { required, limit } => {
                write!(
                    f,
                    "macro needs stack depth {required} at its endpoints, with limit {limit}"
                )
            }
            Self::NoSchedule { limit } => {
                write!(
                    f,
                    "no stack schedule found with depth limit {limit} and SWAP1–SWAP16"
                )
            }
        }
    }
}

impl std::error::Error for ScheduleError {}

pub trait AStarScheduler: Sized + Sync + Send {
    /// Orders nodes that tie on score and cost. Must not affect which costs are reachable.
    fn tie_break(&self, _state: &BackwardsMachine) -> u32 {
        0
    }

    fn schedule(self, graph: &IRGraph, max_stack_depth: usize) -> (Vec<Step>, SchedulingTracker) {
        self.try_schedule(graph, max_stack_depth)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn try_schedule(
        mut self,
        graph: &IRGraph,
        max_stack_depth: usize,
    ) -> Result<(Vec<Step>, SchedulingTracker), ScheduleError> {
        let required = graph.input_ids.len().max(graph.output_ids.len());
        if required > max_stack_depth {
            return Err(ScheduleError::EndpointTooDeep {
                required,
                limit: max_stack_depth,
            });
        }

        let no_schedule = || ScheduleError::NoSchedule {
            limit: max_stack_depth,
        };
        let mut tracker = SchedulingTracker::default();

        let info = ScheduleInfo::from(graph);
        let start = BackwardsMachine::new(
            graph.output_ids.iter().rev().cloned().collect(),
            graph.nodes.iter().map(|node| node.blocked_by).collect(),
        );
        let est_capacity = self
            .estimate_explored_map_size(info, &start, max_stack_depth)
            .min(MAX_INITIAL_CAPACITY);
        let mut queue: ScheduleQueue = BinaryHeap::with_capacity(est_capacity);
        let mut explored: ExploredMap =
            HashMap::with_capacity_and_hasher(est_capacity, Default::default());

        let score = self.estimate_remaining_cost(info, &start, 0);
        queue.push(ScheduleNode {
            state: start.clone(),
            cost: 0,
            score,
            at_end: start.all_done(),
            tie_break: self.tie_break(&start),
        });

        // 1. Pop top of priority queue (node closest to end according to actual cost + estimated
        //    remaining distance).
        while let Some(mut node) = queue.pop() {
            let came_from = hash_one_off(&node.state);
            // 2a. If the shortest node is the end we know we found our solution, accumulate the
            // steps and return.
            if node.at_end {
                let mut state_key = came_from;
                let mut all_steps = vec![];
                while let Some(e) = explored.remove(&state_key) {
                    all_steps.extend(e.steps.into_iter().rev());
                    state_key = e.came_from;
                }

                let mut final_swaps = vec![];
                node.state
                    .swap_to_target(info, &mut final_swaps)
                    .map_err(|_| no_schedule())?;
                final_swaps.reverse();
                all_steps.extend(final_swaps);

                let explored_size = explored.len();

                tracker.record_end(node.cost, est_capacity, explored_size);
                return Ok((all_steps, tracker));
            }

            // 2b. Not at the end so we explore all possible neighbours.
            //
            queue.extend(get_actions(info, &node.state).filter_map(|action| {
                let mut new_state = node.state.clone();
                let mut steps = Vec::new();
                let at_end = new_state.apply(info, action, &mut steps).ok()?;
                if new_state.stack.len() > max_stack_depth {
                    return None;
                }
                let new_cost = node.cost + steps.iter().map(|step| step.cost()).sum::<u32>();
                tracker.total_explored += 1;
                let new_state_hash = hash_one_off(&new_state);

                match explored.get(&new_state_hash) {
                    Some(e) => new_cost < e.cost,
                    None => true,
                }
                .then(|| {
                    let out = explored.insert(
                        new_state_hash,
                        Explored {
                            came_from,
                            cost: new_cost,
                            steps,
                        },
                    );
                    tracker.total_collisions += if out.is_some() { 1 } else { 0 };
                    let score = new_cost + self.estimate_remaining_cost(info, &new_state, new_cost);
                    ScheduleNode {
                        tie_break: self.tie_break(&new_state),
                        state: new_state,
                        cost: new_cost,
                        score,
                        at_end,
                    }
                })
            }));
        }

        Err(no_schedule())
    }

    fn estimate_explored_map_size(
        &mut self,
        _info: ScheduleInfo,
        start_state: &BackwardsMachine,
        max_stack_depth: usize,
    ) -> usize {
        let blocks = start_state.total_blocked() as usize;
        blocks
            .saturating_mul(blocks)
            .saturating_mul(max_stack_depth)
            .saturating_mul(3)
            .min(MAX_INITIAL_CAPACITY)
    }

    fn estimate_remaining_cost(
        &self,
        _info: ScheduleInfo,
        _state: &BackwardsMachine,
        _cost: u32,
    ) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduling::schedulers::Dijkstra;

    #[test]
    fn scheduler_reservation_is_bounded() {
        let start = BackwardsMachine::new(vec![], vec![Some(1); 34]);
        let info = ScheduleInfo {
            nodes: &[],
            target_input_stack: &[],
            variants: &[],
        };
        for depth in [1024, usize::MAX] {
            let estimate = Dijkstra.estimate_explored_map_size(info, &start, depth);
            assert!(estimate <= 4096, "estimated {estimate} entries");
        }
    }
}
