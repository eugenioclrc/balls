use crate::scheduling::ir::CompNodeId;
use crate::scheduling::{BackwardsMachine, ScheduleInfo};
use crate::Searchable;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum Action {
    Unpop(CompNodeId),
    Dedup(usize, usize),
    UndoEffect(CompNodeId),
    UndoComp(CompNodeId, usize, bool),
    /// Swaps a finished input on top of the stack into its place on the input stack.
    Settle(usize),
}

/// Index a finished input on top of the stack has to move to. Doing this before the search ends lets
/// later pops and effects cover the input that the swap brings up.
fn settle_index(info: ScheduleInfo, machine: &BackwardsMachine) -> Option<usize> {
    let (top, rest) = machine.stack.split_last()?;
    if machine.blocked_by[*top].is_some() {
        return None;
    }
    let index = info.target_input_stack.iter().position(|id| id == top)?;
    (index < rest.len() && rest.len() - index <= 16).then_some(index)
}

pub fn get_actions<'a>(
    info: ScheduleInfo<'a>,
    machine: &'a BackwardsMachine,
) -> impl Iterator<Item = Action> + 'a {
    let unpoppable: Vec<_> = (0..info.nodes.len())
        .filter(|id| {
            machine.blocked_by[*id] == Some(0)
                && info.nodes[*id].produces_value
                && !machine.stack.contains(id)
        })
        .collect();

    let total_stack_el = machine.stack.len();
    let deepest_idx = total_stack_el.saturating_sub(17);

    (deepest_idx..total_stack_el)
        .filter_map(move |i| {
            (deepest_idx..total_stack_el).find_map(|j| {
                if i != j && machine.stack[i] == machine.stack[j] {
                    Some(Action::Dedup(i, j))
                } else {
                    None
                }
            })
        })
        .chain(unpoppable.clone().into_iter().map(Action::Unpop))
        .chain(
            (0..info.nodes.len())
                .filter_map(move |id| {
                    if machine.blocked_by[id] != Some(0) || unpoppable.contains(&id) {
                        return None;
                    }
                    if info.nodes[id].produces_value {
                        let idx = machine.stack.iter().index_of(&id).unwrap_or_else(|| {
                            panic!(
                        "Not-yet-done, comp node with 0 blocks not on stack (id: {}, stack: {:?})",
                        id, machine.stack
                    )
                        });
                        if idx < machine.stack.len().saturating_sub(17) {
                            None
                        } else {
                            let mut undos = vec![Action::UndoComp(id, idx, false)];
                            if info.variants[id].is_some() {
                                undos.push(Action::UndoComp(id, idx, true));
                            }
                            Some(undos)
                        }
                    } else {
                        Some(vec![Action::UndoEffect(id)])
                    }
                })
                .flatten(),
        )
        .chain(settle_index(info, machine).map(Action::Settle))
}
