use super::actions::{get_actions, Action};
use super::bound::{BoundScratch, Held, SwapBound};
use crate::scheduling::ir::IRGraph;
use crate::scheduling::{BackwardsMachine, ScheduleInfo, Step};
use crate::CommaSeparatable;
use crate::TimeDelta;
use rayon::prelude::*;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct SchedulingTracker {
    start: Instant,
    total_time: f64,
    final_cost: u32,
    total_explored: usize,
    total_expanded: usize,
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
        eprintln!("{}expanded: {}", indent, self.total_expanded.comma_sep());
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
            total_expanded: 0,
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
    fn schedule(self, graph: &IRGraph, max_stack_depth: usize) -> (Vec<Step>, SchedulingTracker) {
        self.try_schedule(graph, max_stack_depth)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn try_schedule(
        self,
        graph: &IRGraph,
        max_stack_depth: usize,
    ) -> Result<(Vec<Step>, SchedulingTracker), ScheduleError> {
        self.search(graph, max_stack_depth)
    }

    /// A* guided by [`Self::estimate_remaining_cost`], which may overestimate. It leaves out
    /// [`Action::Settle`]: the estimate does not count unsettled inputs, so once every node is
    /// unblocked nothing would steer the search through their orderings.
    fn search(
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
                // Only a start that is already at the end still has SWAPs to pay here.
                let cost = node.cost + final_swaps.iter().map(Step::cost).sum::<u32>();
                final_swaps.reverse();
                all_steps.extend(final_swaps);

                let explored_size = explored.len();

                tracker.record_end(cost, est_capacity, explored_size);
                return Ok((all_steps, tracker));
            }

            tracker.total_expanded += 1;
            // 2b. Not at the end so we explore all possible neighbours.
            //
            let actions = get_actions(info, &node.state)
                .filter(|action| !matches!(action, Action::Settle(_)));
            queue.extend(actions.filter_map(|action| {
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
                    let score = new_cost
                        .saturating_add(self.estimate_remaining_cost(info, &new_state, new_cost));
                    ScheduleNode {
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

/// A state queued by [`schedule_dijkstra`], popped by lowest `cost` and then by most progress.
/// `cost` bounds the SWAPs of any schedule through the state. It starts at `own`, which is `g`
/// plus the lower bound on the remaining SWAPs, and rises to the cost of its next pricier children.
struct Pending {
    cost: u32,
    blocked: u32,
    own: u32,
    g: u32,
    state: Box<[u32]>,
}

/// Packs the stack and `blocked_by` into one allocation, with `u32::MAX` for a done node.
fn pack(m: &BackwardsMachine, held: &Held) -> Box<[u32]> {
    let held = held.0.iter().flat_map(|&w| [w as u32, (w >> 32) as u32]);
    let ids = m.stack.iter().map(|&id| id as u32);
    held.chain(ids)
        .chain(m.blocked_by.iter().map(|b| b.unwrap_or(u32::MAX)))
        .collect()
}

fn unpack(packed: &[u32], m: &mut BackwardsMachine, held: &mut Held) {
    let (words, packed) = packed.split_at(held.0.len() * 2);
    for (i, word) in held.0.iter_mut().enumerate() {
        *word = u64::from(words[2 * i]) | u64::from(words[2 * i + 1]) << 32;
    }
    let (stack, blocked_by) = packed.split_at(packed.len() - m.blocked_by.len());
    m.stack.clear();
    m.stack.extend(stack.iter().map(|&id| id as usize));
    m.blocked_by.clear();
    m.blocked_by
        .extend(blocked_by.iter().map(|&b| (b != u32::MAX).then_some(b)));
}

/// Pending states bucketed by `(cost, blocked)`; each bucket pops its newest state first.
type Frontier = BTreeMap<(u32, u32), Vec<Pending>>;

fn push(frontier: &mut Frontier, pending: Pending) {
    frontier
        .entry((pending.cost, pending.blocked))
        .or_default()
        .push(pending);
}

/// Pops up to `limit` states that share the lowest pending cost.
fn take_batch(frontier: &mut Frontier, limit: usize) -> Vec<Pending> {
    let mut batch = Vec::new();
    while batch.len() < limit {
        let Some(mut bucket) = frontier.first_entry() else {
            break;
        };
        if batch
            .first()
            .is_some_and(|p: &Pending| p.cost != bucket.key().0)
        {
            break;
        }
        let states = bucket.get_mut();
        let take = (limit - batch.len()).min(states.len());
        batch.extend(states.drain(states.len() - take..).rev());
        if states.is_empty() {
            bucket.remove();
        }
    }
    batch
}

/// Shards of `explored`, each merged by one thread. The shard takes middle hash bits, since
/// hashbrown indexes buckets with the low bits and tags them with the top ones.
const SHARDS: usize = 32;
/// Batches start at one state and grow by one per `BATCH_GROWTH` expansions, so small macros keep
/// the sequential best-first dive. Batch sizes depend only on the search, never on the thread count.
const BATCH_GROWTH: usize = 64;
const MAX_BATCH: usize = 4096;
/// Smaller batches run on the calling thread, so small macros never start the thread pool.
const PARALLEL_BATCH: usize = 64;
const CHUNK: usize = 16;

fn shard_of(key: u64) -> usize {
    (key >> 32) as usize % SHARDS
}

/// A child at the batch's cost, not yet known to beat the stored entry of its shard.
struct Candidate {
    key: u64,
    /// Position in the sequential order: batch index, then action index.
    seq: u64,
    explored: Explored,
    /// `None` for a complete schedule.
    pending: Option<Pending>,
}

struct Expanded {
    /// Cost of each state's next pricier children, in batch order.
    next: Vec<Option<u32>>,
    by_shard: Vec<Vec<Candidate>>,
    expanded: usize,
    explored: usize,
}

struct Merged {
    /// Accepted states with their `seq`, so they are queued in sequential order: the shard of a
    /// state depends on its hash, and ahash seeds differ per process.
    accepted: Vec<(u64, Pending)>,
    /// First complete schedule of the shard: `(seq, key, cost)`.
    end: Option<(u64, u64, u32)>,
    collisions: usize,
}

struct Scratch {
    state: BackwardsMachine,
    child: BackwardsMachine,
    held: Held,
    child_held: Held,
    steps: Vec<Step>,
    bound: BoundScratch,
}

struct Layer<'a> {
    info: ScheduleInfo<'a>,
    max_stack_depth: usize,
    explored: &'a [ExploredMap],
    start: &'a BackwardsMachine,
    bound: &'a SwapBound,
}

impl Layer<'_> {
    fn get(&self, key: u64) -> Option<&Explored> {
        self.explored[shard_of(key)].get(&key)
    }

    fn expand_chunk(&self, first: usize, chunk: &[Pending]) -> Expanded {
        let mut scratch = Scratch {
            state: self.start.clone(),
            child: self.start.clone(),
            held: Held::new(self.info.nodes.len()),
            child_held: Held::new(self.info.nodes.len()),
            steps: Vec::new(),
            bound: BoundScratch::default(),
        };
        let mut out = Expanded {
            next: Vec::with_capacity(chunk.len()),
            by_shard: (0..SHARDS).map(|_| Vec::new()).collect(),
            expanded: 0,
            explored: 0,
        };
        for (offset, item) in chunk.iter().enumerate() {
            let next = self.expand((first + offset) as u64, item, &mut scratch, &mut out);
            out.next.push(next);
        }
        out
    }

    /// Stores the children that cost exactly `item.cost` and returns the cost of the cheapest
    /// pricier one. Cheaper children were handled when the state was popped at their cost.
    fn expand(
        &self,
        index: u64,
        item: &Pending,
        s: &mut Scratch,
        out: &mut Expanded,
    ) -> Option<u32> {
        unpack(&item.state, &mut s.state, &mut s.held);
        let came_from = hash_one_off(&(&s.state, &s.held));
        if self.get(came_from).is_some_and(|e| e.cost < item.g) {
            return None;
        }
        out.expanded += 1;
        let mut next = None;
        for (action_index, action) in get_actions(self.info, &s.state).enumerate() {
            s.child.stack.clone_from(&s.state.stack);
            s.child.blocked_by.clone_from(&s.state.blocked_by);
            s.child_held.0.clone_from(&s.held.0);
            s.steps.clear();
            if !s.child_held.update(self.info, &s.state, &action) {
                continue;
            }
            let Ok(at_end) = s.child.apply(self.info, action, &mut s.steps) else {
                continue;
            };
            if s.child.stack.len() > self.max_stack_depth {
                continue;
            }
            let g = item.g + s.steps.iter().map(Step::cost).sum::<u32>();
            let remaining = if at_end {
                0
            } else {
                self.bound
                    .remaining_swaps(&s.child, &s.child_held, &mut s.bound)
            };
            // The parent's bound also holds for schedules through the child.
            let cost = item.own.max(g + remaining);
            if cost != item.cost {
                if cost > item.cost {
                    next = Some(next.map_or(cost, |n: u32| n.min(cost)));
                }
                continue;
            }
            out.explored += 1;
            let key = hash_one_off(&(&s.child, &s.child_held));
            if self.get(key).is_some_and(|e| g >= e.cost) {
                continue;
            }
            let pending = (!at_end).then(|| Pending {
                cost,
                blocked: s.child.total_blocked(),
                own: cost,
                g,
                state: pack(&s.child, &s.child_held),
            });
            out.by_shard[shard_of(key)].push(Candidate {
                key,
                seq: (index << 32) | action_index as u64,
                explored: Explored {
                    came_from,
                    cost: g,
                    steps: s.steps.clone(),
                },
                pending,
            });
        }
        next
    }
}

/// Inserts candidates in sequential order, so the first one to reach a state wins as it would on
/// one thread.
fn merge(explored: &mut ExploredMap, chunks: Vec<Vec<Candidate>>) -> Merged {
    let mut merged = Merged {
        accepted: Vec::new(),
        end: None,
        collisions: 0,
    };
    for candidate in chunks.into_iter().flatten() {
        let cost = candidate.explored.cost;
        if explored.get(&candidate.key).is_some_and(|e| cost >= e.cost) {
            continue;
        }
        let out = explored.insert(candidate.key, candidate.explored);
        merged.collisions += usize::from(out.is_some());
        match candidate.pending {
            Some(pending) => merged.accepted.push((candidate.seq, pending)),
            None => merged.end = merged.end.or(Some((candidate.seq, candidate.key, cost))),
        }
    }
    merged
}

/// Expands one batch in parallel and merges it into `explored` by shard. Returns the first
/// complete schedule in sequential order as `(cost, key)`.
fn search_batch(
    layer: &Layer,
    batch: Vec<Pending>,
    explored: &mut [ExploredMap],
    frontier: &mut Frontier,
    tracker: &mut SchedulingTracker,
) -> Option<(u32, u64)> {
    let parallel = batch.len() >= PARALLEL_BATCH;
    let layer = Layer { explored, ..*layer };
    let expand = |(i, chunk): (usize, &[Pending])| layer.expand_chunk(i * CHUNK, chunk);
    let expanded: Vec<Expanded> = if parallel {
        batch.par_chunks(CHUNK).enumerate().map(expand).collect()
    } else {
        batch.chunks(CHUNK).enumerate().map(expand).collect()
    };

    let mut by_shard: Vec<Vec<Vec<Candidate>>> = (0..SHARDS).map(|_| Vec::new()).collect();
    let mut next = Vec::with_capacity(batch.len());
    for chunk in expanded {
        tracker.total_expanded += chunk.expanded;
        tracker.total_explored += chunk.explored;
        next.extend(chunk.next);
        for (shard, candidates) in by_shard.iter_mut().zip(chunk.by_shard) {
            if !candidates.is_empty() {
                shard.push(candidates);
            }
        }
    }
    for (item, next) in batch.into_iter().zip(next) {
        if let Some(cost) = next {
            push(frontier, Pending { cost, ..item });
        }
    }

    let merged: Vec<Merged> = if parallel {
        let shards = explored.par_iter_mut().zip(by_shard);
        shards.map(|(map, chunks)| merge(map, chunks)).collect()
    } else {
        let shards = explored.iter_mut().zip(by_shard);
        shards.map(|(map, chunks)| merge(map, chunks)).collect()
    };
    tracker.total_collisions += merged.iter().map(|shard| shard.collisions).sum::<usize>();
    if let Some((_, key, cost)) = merged.iter().filter_map(|shard| shard.end).min() {
        return Some((cost, key));
    }
    let mut accepted: Vec<_> = merged
        .into_iter()
        .flat_map(|shard| shard.accepted)
        .collect();
    accepted.sort_unstable_by_key(|&(seq, _)| seq);
    accepted.into_iter().for_each(|(_, p)| push(frontier, p));
    None
}

/// Dijkstra over the SWAP cost, ordered as A* by [`SwapBound`] and without the schedules that
/// [`Held`] rules out. The first generated end of the cheapest layer is optimal, since the
/// final stack adjustment is part of its cost. Expansion is partial: a state only stores children
/// of the cost it is popped at and is requeued for its pricier ones, so most children in the
/// optimal layer are never created. States of one cost are expanded in parallel batches, and the
/// result does not depend on the thread count.
///
/// Returns `None` after about `max_expanded` expansions, a count that is the same in every run.
pub(crate) fn schedule_dijkstra(
    graph: &IRGraph,
    max_stack_depth: usize,
    max_expanded: usize,
) -> Option<Result<(Vec<Step>, SchedulingTracker), ScheduleError>> {
    let required = graph.input_ids.len().max(graph.output_ids.len());
    if required > max_stack_depth {
        return Some(Err(ScheduleError::EndpointTooDeep {
            required,
            limit: max_stack_depth,
        }));
    }
    let info = ScheduleInfo::from(graph);
    let start = BackwardsMachine::new(
        graph.output_ids.iter().rev().cloned().collect(),
        graph.nodes.iter().map(|node| node.blocked_by).collect(),
    );
    search_min_swaps(info, start, max_stack_depth, max_expanded)
}

fn search_min_swaps(
    info: ScheduleInfo,
    mut start: BackwardsMachine,
    max_stack_depth: usize,
    max_expanded: usize,
) -> Option<Result<(Vec<Step>, SchedulingTracker), ScheduleError>> {
    let no_schedule = || ScheduleError::NoSchedule {
        limit: max_stack_depth,
    };
    let mut tracker = SchedulingTracker::default();
    if start.all_done() {
        let mut steps = vec![];
        if start.swap_to_target(info, &mut steps).is_err() {
            return Some(Err(no_schedule()));
        }
        steps.reverse();
        tracker.record_end(steps.iter().map(Step::cost).sum(), 0, 0);
        return Some(Ok((steps, tracker)));
    }

    let mut explored: Vec<ExploredMap> = (0..SHARDS).map(|_| ExploredMap::default()).collect();
    let mut frontier = Frontier::new();
    push(
        &mut frontier,
        Pending {
            cost: 0,
            blocked: start.total_blocked(),
            own: 0,
            g: 0,
            state: pack(&start, &Held::new(info.nodes.len())),
        },
    );
    let layer = Layer {
        info,
        max_stack_depth,
        explored: &[],
        start: &start,
        bound: &SwapBound::new(info),
    };
    // Batches grow anew in every cost layer: a wide batch would slow the dive to an end.
    let (mut layer_cost, mut layer_start) = (0, 0);
    let (cost, mut key) = loop {
        let Some(&(lowest_cost, _)) = frontier.keys().next() else {
            return Some(Err(no_schedule()));
        };
        if tracker.total_expanded > max_expanded {
            return None;
        }
        if lowest_cost != layer_cost {
            (layer_cost, layer_start) = (lowest_cost, tracker.total_expanded);
        }
        let limit = ((tracker.total_expanded - layer_start) / BATCH_GROWTH).clamp(1, MAX_BATCH);
        let batch = take_batch(&mut frontier, limit);
        let end = search_batch(&layer, batch, &mut explored, &mut frontier, &mut tracker);
        if let Some(end) = end {
            break end;
        }
    };

    let explored_size = explored.iter().map(ExploredMap::len).sum();
    let mut steps = vec![];
    while let Some(e) = explored[shard_of(key)].remove(&key) {
        steps.extend(e.steps.into_iter().rev());
        key = e.came_from;
    }
    tracker.record_end(cost, 0, explored_size);
    Some(Ok((steps, tracker)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduling::exact::verify_swap_witness;
    use crate::scheduling::ir::CompNode;
    use crate::scheduling::schedulers::{Dijkstra, Guessooor};
    use crate::transformer::ir_gen::set_blocked_count;

    /// A small deterministic generator (xorshift64*), so failures name a reproducible seed.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
        }
    }

    /// Small graphs; one in eight has enough inputs to put values out of reach of DUP and SWAP.
    fn random_graph(random: &mut Random) -> IRGraph {
        let inputs = if random.below(8) == 0 {
            14 + random.below(5)
        } else {
            random.below(5)
        };
        let ops = 1 + random.below(if inputs > 5 { 3 } else { 8 });
        let mut nodes: Vec<CompNode> = (0..inputs).map(|_| CompNode::lone(true)).collect();
        for id in inputs..inputs + ops {
            let values: Vec<_> = (0..id).filter(|&v| nodes[v].produces_value).collect();
            let arity = [0, 0, 1, 1, 2, 2, 2, 3][random.below(8)];
            let operands = (0..arity)
                .filter(|_| !values.is_empty())
                .map(|_| values[random.below(values.len().max(1))])
                .collect();
            let post = (inputs..id).filter(|_| random.below(6) == 0).collect();
            nodes.push(CompNode::new(random.below(4) != 0, operands, post));
        }
        let values: Vec<_> = (0..nodes.len())
            .filter(|&v| nodes[v].produces_value)
            .collect();
        let input_ids: Vec<_> = (0..inputs).rev().collect();
        let mut output_ids: Vec<_> = (0..random.below(5))
            .filter(|_| !values.is_empty())
            .map(|_| values[random.below(values.len().max(1))])
            .collect();
        if inputs > 5 {
            // Many dropped inputs would make the plain search explode.
            output_ids.extend(&input_ids);
            let (a, b) = (random.below(inputs), random.below(output_ids.len()));
            output_ids.swap(a, b);
        }
        set_blocked_count(&input_ids, &output_ids, &mut nodes);
        let variants = nodes
            .iter()
            .map(|node| (node.operands.len() == 2 && random.below(3) == 0).then(|| vec![1, 0]))
            .collect();
        IRGraph {
            input_ids,
            output_ids,
            nodes,
            variants,
        }
    }

    fn cost(info: ScheduleInfo, start: &BackwardsMachine, depth: usize) -> Option<u32> {
        let found = search_min_swaps(info, start.clone(), depth, usize::MAX)?.ok()?;
        Some(found.1.final_cost)
    }

    /// The minimum SWAPs by plain Dijkstra, or `Err` once it takes more than `limit` states.
    fn plain_cost(
        info: ScheduleInfo,
        start: &BackwardsMachine,
        depth: usize,
        limit: usize,
    ) -> Result<Option<u32>, ()> {
        let mut best = HashMap::from([(start.clone(), 0)]);
        let mut queue = BTreeMap::from([(0, vec![(start.clone(), start.all_done())])]);
        while let Some((cost, states)) = queue.pop_first() {
            let mut states = states;
            while let Some((state, at_end)) = states.pop() {
                if best[&state] < cost {
                    continue;
                }
                if at_end {
                    return Ok(Some(cost));
                }
                for action in get_actions(info, &state) {
                    let (mut child, mut steps) = (state.clone(), vec![]);
                    let Ok(at_end) = child.apply(info, action, &mut steps) else {
                        continue;
                    };
                    let child_cost = cost + steps.iter().map(Step::cost).sum::<u32>();
                    let known = best.get(&child).is_some_and(|&c| c <= child_cost);
                    if known || child.stack.len() > depth {
                        continue;
                    }
                    if best.len() == limit {
                        return Err(());
                    }
                    best.insert(child.clone(), child_cost);
                    if child_cost == cost {
                        states.push((child, at_end));
                    } else {
                        queue.entry(child_cost).or_default().push((child, at_end));
                    }
                }
            }
        }
        Ok(None)
    }

    #[test]
    fn bounded_search_matches_plain_dijkstra() {
        const LIMIT: usize = 1_000;
        let (mut compared, mut with_swaps, mut exact_sum, mut bound_sum) = (0, 0, 0, 0);
        for seed in 1..=100 {
            let mut random = Random(seed);
            (0..8).for_each(|_| {
                random.below(2);
            });
            let graph = random_graph(&mut random);
            let info = ScheduleInfo::from(&graph);
            let bound = SwapBound::new(info);
            let ends = graph.input_ids.len().max(graph.output_ids.len());
            let depth = [ends + random.below(4), 1024][random.below(2)];
            // Compare from the start and from every state of a random walk.
            let mut state = BackwardsMachine::new(
                graph.output_ids.iter().rev().copied().collect(),
                graph.nodes.iter().map(|node| node.blocked_by).collect(),
            );
            if plain_cost(info, &state, depth, LIMIT).is_ok_and(|cost| cost.is_some()) {
                let (steps, tracker) = Dijkstra.schedule(&graph, depth);
                let replayed = verify_swap_witness(&graph, depth, &steps);
                assert_eq!(replayed, Ok(tracker.final_cost), "seed {seed}: {graph:?}");
            }
            while !state.all_done() && state.stack.len() <= depth {
                if let Ok(exact) = plain_cost(info, &state, depth, LIMIT) {
                    let context = || format!("seed {seed}, depth {depth}: {state:?} in {graph:?}");
                    assert_eq!(cost(info, &state, depth), exact, "{}", context());
                    let held = Held::new(graph.nodes.len());
                    let scratch = &mut BoundScratch::default();
                    let remaining = bound.remaining_swaps(&state, &held, scratch);
                    if let Some(exact) = exact {
                        assert!(remaining <= exact, "{}", context());
                        with_swaps += u32::from(exact > 0);
                        exact_sum += exact;
                        bound_sum += remaining;
                    }
                    compared += 1;
                }
                let actions: Vec<_> = get_actions(info, &state).collect();
                let Some(action) = actions.get(random.below(actions.len().max(1))) else {
                    break;
                };
                if state.apply(info, action.clone(), &mut vec![]).is_err() {
                    break;
                }
            }
        }
        eprintln!(
            "{compared} states, {with_swaps} need SWAPs, bound covers {bound_sum} of {exact_sum}"
        );
        assert!(with_swaps > 0);
    }

    fn inputs_to_outputs(inputs: usize, output_ids: Vec<usize>) -> IRGraph {
        let input_ids: Vec<_> = (0..inputs).rev().collect();
        let mut nodes = vec![CompNode::lone(true); inputs];
        set_blocked_count(&input_ids, &output_ids, &mut nodes);
        IRGraph {
            input_ids,
            output_ids,
            nodes,
            variants: vec![None; inputs],
        }
    }

    #[test]
    fn heuristic_does_not_search_input_orderings() {
        let graph = inputs_to_outputs(14, (0..7).rev().collect());
        let (_, tracker) = Guessooor::new(0.035).search(&graph, 1024).unwrap();
        let expanded = tracker.total_expanded;
        assert!(expanded < 20_000, "{expanded} states expanded");
    }

    #[test]
    fn heuristic_reports_the_swaps_of_a_finished_start() {
        let graph = inputs_to_outputs(2, vec![1, 0]);
        let (steps, tracker) = Dijkstra.search(&graph, 1024).unwrap();
        assert_eq!(steps, [Step::Swap(1)]);
        assert_eq!(tracker.final_cost, 1);
    }

    #[test]
    fn exact_search_gives_up_after_its_budget() {
        let graph = random_graph(&mut Random(1));
        assert!(schedule_dijkstra(&graph, 1024, usize::MAX).is_some());
        assert!(schedule_dijkstra(&graph, 1024, 0).is_none());
    }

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
