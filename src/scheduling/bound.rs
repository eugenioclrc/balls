//! Lower bound on the SWAPs a backward state still needs.
//!
//! Without SWAPs the backward stack is strictly last-in first-out. Call the lowest copy of a value
//! its base. Every other copy can be deduplicated against a lower one, but a base only leaves the
//! stack when its node is undone, and the base of an input never leaves. So two values conflict
//! when one of them, `z`, has the lower base while the other, `x`, can only be resolved after `z`:
//! - `x` is computed from, or ordered before, `z`, so `z` has to be undone first;
//! - `x` is an input and `z` is not, so `x` would stay on top of a value that has to leave;
//! - both are inputs and `x` belongs below `z`.
//!
//! Popping, pushing and deduplicating the top never move a base, so a conflict lasts until a SWAP
//! raises `z` to the top or lowers a copy of `x` from the top to below `z`. One SWAP raises one
//! copy and lowers one, so it resolves at most two conflicts that share neither `z` nor `x`.

use super::actions::Action;
use super::{BackwardsMachine, ScheduleInfo};

const MAX_DUP_DEPTH: usize = 16;

/// Bit sets over node ids, one row per node.
struct Rows {
    words: usize,
    bits: Vec<u64>,
}

impl Rows {
    fn new(nodes: usize) -> Self {
        let words = nodes.div_ceil(64);
        Self {
            words,
            bits: vec![0; words * nodes],
        }
    }

    fn row(&self, id: usize) -> &[u64] {
        &self.bits[id * self.words..][..self.words]
    }

    fn set(&mut self, id: usize, bit: usize) {
        self.bits[id * self.words + bit / 64] |= 1 << (bit % 64);
    }

    fn has(&self, id: usize, bit: usize) -> bool {
        self.row(id)[bit / 64] >> (bit % 64) & 1 == 1
    }
}

pub(crate) struct SwapBound {
    /// `x` in `after[z]`: `z` conflicts with `x` when the base of `z` is the lower one.
    after: Rows,
    /// Subset of `after[z]` that is pushed while `z` is on the stack, unless it is there already.
    forced: Rows,
    /// Subset of `forced[z]` that is always pushed after `z`, when neither was pushed yet.
    unavoidable: Rows,
}

#[derive(Default)]
pub(crate) struct BoundScratch {
    on_stack: Vec<u64>,
    unfinished: Vec<u64>,
    below: Vec<u64>,
    row: Vec<u64>,
    common: Vec<u64>,
    raised: Vec<u64>,
    lowered: Vec<u64>,
    /// Index of the last seen copy per value.
    last: Vec<usize>,
}

impl BoundScratch {
    fn reset(&mut self, words: usize, m: &BackwardsMachine) {
        for (set, value) in [
            (&mut self.on_stack, 0),
            (&mut self.unfinished, 0),
            (&mut self.below, 0),
            (&mut self.row, 0),
            (&mut self.common, u64::MAX),
            (&mut self.raised, 0),
            (&mut self.lowered, 0),
        ] {
            set.clear();
            set.resize(words, value);
        }
        self.last.clear();
        self.last.resize(m.blocked_by.len(), usize::MAX);
        for &id in &m.stack {
            self.on_stack[id / 64] |= 1 << (id % 64);
        }
        for (id, blocked) in m.blocked_by.iter().enumerate() {
            self.unfinished[id / 64] |= u64::from(blocked.is_some()) << (id % 64);
        }
    }
}

impl SwapBound {
    pub(crate) fn new(info: ScheduleInfo) -> Self {
        let n = info.nodes.len();
        let mut position = vec![None; n];
        for (index, &id) in info.target_input_stack.iter().enumerate() {
            position[id] = Some(index);
        }
        // `deps[z]`: nodes that can only be undone after `z`. Ids are not topologically sorted
        // for every graph a caller can build, so close the relation explicitly.
        let mut deps = Rows::new(n);
        let mut consumers = vec![Vec::new(); n];
        for (id, node) in info.nodes.iter().enumerate() {
            for &dep in node.operands.iter().chain(&node.post) {
                deps.set(id, dep);
            }
            for &dep in &node.operands {
                consumers[dep].push(id);
            }
        }
        for mid in 0..n {
            let via = deps.row(mid).to_vec();
            for id in (0..n).filter(|&id| id != mid) {
                if deps.has(id, mid) {
                    let row = &mut deps.bits[id * deps.words..][..via.len()];
                    row.iter_mut().zip(&via).for_each(|(row, via)| *row |= via);
                }
            }
        }

        let mut after = Rows::new(n);
        let mut forced = Rows::new(n);
        let mut unavoidable = Rows::new(n);
        for z in (0..n).filter(|&z| info.nodes[z].produces_value) {
            for x in (0..n).filter(|&x| x != z && info.nodes[x].produces_value) {
                let (conflicts, is_forced) = match (position[z], position[x]) {
                    (Some(z_pos), Some(x_pos)) => (x_pos < z_pos, true),
                    (Some(_), None) => (false, false),
                    (None, x_pos) => (
                        x_pos.is_some() || deps.has(z, x),
                        consumers[x].iter().any(|&w| deps.has(w, z)),
                    ),
                };
                if !conflicts {
                    continue;
                }
                after.set(z, x);
                if !is_forced {
                    continue;
                }
                forced.set(z, x);
                let pushed_first = |c: usize| {
                    !consumers[x].is_empty()
                        && consumers[x].iter().all(|&w| {
                            deps.has(c, w) || (c == w && Self::always_deeper(info, w, z, x))
                        })
                };
                if consumers[z].iter().any(|&c| pushed_first(c)) {
                    unavoidable.set(z, x);
                }
            }
        }
        Self {
            after,
            forced,
            unavoidable,
        }
    }

    /// Whether undoing `node` pushes its first `z` below its first `x` in every variant.
    fn always_deeper(info: ScheduleInfo, node: usize, z: usize, x: usize) -> bool {
        let operands = &info.nodes[node].operands;
        let first = |mut order: &mut dyn Iterator<Item = usize>| {
            Iterator::find(&mut order, |&id| id == z || id == x) == Some(z)
        };
        first(&mut operands.iter().rev().copied())
            && info.variants[node]
                .as_ref()
                .is_none_or(|variant| first(&mut variant.iter().rev().map(|&i| operands[i])))
    }

    /// Lower bound on the SWAPs of any schedule from `m`. It is 0 once the search is done.
    /// `held` has the values that [`Held`] committed to a SWAP.
    pub(crate) fn remaining_swaps(
        &self,
        m: &BackwardsMachine,
        held: &Held,
        s: &mut BoundScratch,
    ) -> u32 {
        s.reset(self.after.words, m);
        let mut conflicts = Conflicts::default();
        for (index, &z) in m.stack.iter().enumerate() {
            let last = std::mem::replace(&mut s.last[z], index);
            s.row.fill(0);
            if last == usize::MAX {
                s.below[z / 64] |= 1 << (z % 64);
                let (after, forced) = (self.after.row(z), self.forced.row(z));
                for w in 0..s.row.len() {
                    // An unfinished value off the stack was never pushed.
                    let coming = s.on_stack[w] | (forced[w] & s.unfinished[w]);
                    s.row[w] = after[w] & !s.below[w] & coming;
                }
                // Either raised or lowered.
                s.row[z / 64] |= held.0[z / 64] & (1 << (z % 64));
            } else if index - last > MAX_DUP_DEPTH {
                // Out of reach of every lower copy until this copy is raised or another lowered.
                s.row[z / 64] |= 1 << (z % 64);
            }
            conflicts.add(z, s);
        }
        let on_stack = conflicts.first.is_some();
        for z in 0..m.blocked_by.len() {
            if m.blocked_by[z].is_none() || s.on_stack[z / 64] >> (z % 64) & 1 == 1 {
                continue;
            }
            for (w, unavoidable) in self.unavoidable.row(z).iter().enumerate() {
                s.row[w] = unavoidable & s.unfinished[w] & !s.on_stack[w];
            }
            conflicts.add(z, s);
        }

        // With one SWAP, the raised copy is below every `z` it does not resolve itself, so it is
        // the lowest one, and the rest needs a common `x` to lower.
        let one_is_enough = !on_stack || !conflicts.others || s.common.iter().any(|&w| w != 0);
        u32::div_ceil(conflicts.disjoint, 2).max(match conflicts.first {
            None => 0,
            Some(_) if one_is_enough => 1,
            Some(_) => 2,
        })
    }
}

/// Values left on top of the stack although they could be removed for free, as a bit set.
///
/// Take a schedule that pushes above such a value and later pops it without a SWAP ever moving it.
/// Removing the value first gives a schedule with the same SWAPs: everything above it sits at most
/// as high as before, since it leaves at most one operand, and it only unblocks other nodes sooner.
/// So the search may commit every value it leaves to being moved by a SWAP.
#[derive(Clone, Hash, PartialEq, Eq)]
pub(crate) struct Held(pub(crate) Vec<u64>);

impl Held {
    pub(crate) fn new(nodes: usize) -> Self {
        Self(vec![0; nodes.div_ceil(64)])
    }

    /// Updates the commitments for `action` on `m`. Returns `false` if it breaks one.
    pub(crate) fn update(
        &mut self,
        info: ScheduleInfo,
        m: &BackwardsMachine,
        action: &Action,
    ) -> bool {
        let Some(&top) = m.stack.last() else {
            return true;
        };
        let (word, bit) = (top / 64, 1u64 << (top % 64));
        let top_index = m.stack.len() - 1;
        match *action {
            Action::Unpop(_) | Action::UndoEffect(_) => {
                if m.blocked_by[top] == Some(0) && info.nodes[top].operands.len() <= 1 {
                    self.0[word] |= bit;
                }
            }
            Action::Dedup(index, _) | Action::UndoComp(_, index, _) if index == top_index => {
                return self.0[word] & bit == 0;
            }
            Action::Dedup(..) => self.0[word] &= !bit,
            Action::Settle(index) => {
                let raised = m.stack[index];
                self.0[word] &= !bit;
                self.0[raised / 64] &= !(1 << (raised % 64));
            }
            Action::UndoComp(raised, ..) => {
                self.0[word] &= !bit;
                self.0[raised / 64] &= !(1 << (raised % 64));
            }
        }
        true
    }
}

#[derive(Default)]
struct Conflicts {
    /// The lowest `z` with a conflict.
    first: Option<usize>,
    /// Whether another `z` has one. `common` then holds each `x` they all share.
    others: bool,
    /// Conflicts found so far that share neither their `z` nor their `x`.
    disjoint: u32,
}

impl Conflicts {
    /// Adds the conflicts of `z` with each `x` in `s.row`.
    fn add(&mut self, z: usize, s: &mut BoundScratch) {
        if s.row.iter().all(|&w| w == 0) {
            return;
        }
        if *self.first.get_or_insert(z) != z {
            self.others = true;
            for (common, row) in s.common.iter_mut().zip(&s.row) {
                *common &= row;
            }
        }
        if s.raised[z / 64] >> (z % 64) & 1 == 1 {
            return;
        }
        let free = s.row.iter().zip(&s.lowered).position(|(r, l)| r & !l != 0);
        if let Some(w) = free {
            let open = s.row[w] & !s.lowered[w];
            s.lowered[w] |= 1 << open.trailing_zeros();
            s.raised[z / 64] |= 1 << (z % 64);
            self.disjoint += 1;
        }
    }
}
