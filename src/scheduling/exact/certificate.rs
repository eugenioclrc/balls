use std::{
    collections::BTreeMap,
    fmt::{self, Write},
};

use super::{verify_swap_witness, IRGraph, State, Step, WitnessError};

pub const FORMAT_VERSION: &str = "oracle-closure-v1";

#[derive(Debug, PartialEq, Eq)]
pub enum CertificateError {
    MalformedLine(usize),
    DuplicateState(usize),
    ModelMismatch,
    Witness(WitnessError),
    CostMismatch,
    InvalidState,
    MissingInitialState,
    GoalInClosure,
    MissingSuccessor,
}

impl fmt::Display for CertificateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedLine(line) => write!(f, "malformed proof artifact at line {line}"),
            Self::DuplicateState(line) => write!(f, "duplicate closure state at line {line}"),
            Self::ModelMismatch => write!(f, "closure model does not match the IR and depth"),
            Self::Witness(error) => write!(f, "invalid closure witness: {error}"),
            Self::CostMismatch => write!(f, "closure cost differs from the witness swap count"),
            Self::InvalidState => write!(f, "invalid state or cost in the closure"),
            Self::MissingInitialState => {
                write!(f, "closure is missing the initial state at cost zero")
            }
            Self::GoalInClosure => {
                write!(f, "closure includes a goal state below the claimed minimum")
            }
            Self::MissingSuccessor => {
                write!(f, "closure is missing a required successor or cost bound")
            }
        }
    }
}

impl std::error::Error for CertificateError {}

#[derive(Debug)]
pub struct OracleCertificate {
    graph: String,
    depth: usize,
    cost: u32,
    closure: BTreeMap<State, u32>,
}

fn write_ids(text: &mut String, ids: &[usize]) {
    write!(text, " {}", ids.len()).unwrap();
    for id in ids {
        write!(text, " {id}").unwrap();
    }
}

fn encode_graph(graph: &IRGraph) -> String {
    let mut text = String::new();
    write_ids(&mut text, &graph.input_ids);
    write_ids(&mut text, &graph.output_ids);
    write!(&mut text, " {}", graph.nodes.len()).unwrap();
    for (node, variant) in graph.nodes.iter().zip(&graph.variants) {
        if let Some(blocked) = node.blocked_by {
            write!(&mut text, " {blocked}").unwrap();
        } else {
            text.push_str(" -");
        }
        write!(&mut text, " {}", u8::from(node.produces_value)).unwrap();
        write_ids(&mut text, &node.operands);
        write_ids(&mut text, &node.post);
        if let Some(indices) = variant {
            write_ids(&mut text, indices);
        } else {
            text.push_str(" -");
        }
    }
    text
}

impl OracleCertificate {
    pub(super) fn new(
        graph: &IRGraph,
        depth: usize,
        cost: u32,
        closure: BTreeMap<State, u32>,
    ) -> Self {
        Self {
            graph: encode_graph(graph),
            depth,
            cost,
            closure,
        }
    }

    /// Serializes the model binding and closure in a stable order.
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "{FORMAT_VERSION}\ndepth {}\ngraph{}\ncost {}\n",
            self.depth, self.graph, self.cost
        );
        for (state, cost) in &self.closure {
            write!(&mut text, "state {cost} ").unwrap();
            if state.done.is_empty() {
                text.push('-');
            } else {
                text.extend(state.done.iter().map(|&done| if done { '1' } else { '0' }));
            }
            for id in &state.stack {
                write!(&mut text, " {id}").unwrap();
            }
            text.push('\n');
        }
        text
    }

    /// Parses a closure artifact. Call [verify_oracle_certificate] to check its claim.
    pub fn from_text(text: &str) -> Result<Self, CertificateError> {
        let mut lines = text.lines();
        if lines.next() != Some(FORMAT_VERSION) {
            return Err(CertificateError::MalformedLine(1));
        }
        let depth = lines
            .next()
            .and_then(|line| line.strip_prefix("depth "))
            .and_then(|value| value.parse().ok())
            .ok_or(CertificateError::MalformedLine(2))?;
        let graph = lines
            .next()
            .and_then(|line| line.strip_prefix("graph"))
            .filter(|value| value.starts_with(' '))
            .ok_or(CertificateError::MalformedLine(3))?;
        let cost = lines
            .next()
            .and_then(|line| line.strip_prefix("cost "))
            .and_then(|value| value.parse().ok())
            .ok_or(CertificateError::MalformedLine(4))?;

        let mut closure = BTreeMap::new();
        for (index, line) in lines.enumerate() {
            let mut fields = line.split_ascii_whitespace();
            let invalid = || CertificateError::MalformedLine(index + 5);
            if fields.next() != Some("state") {
                return Err(invalid());
            }
            let cost = fields
                .next()
                .and_then(|field| field.parse().ok())
                .ok_or_else(invalid)?;
            let done = match fields.next().ok_or_else(invalid)? {
                "-" => vec![],
                bits => bits
                    .bytes()
                    .map(|bit| match bit {
                        b'0' => Ok(false),
                        b'1' => Ok(true),
                        _ => Err(invalid()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            };
            let stack = fields
                .map(|field| field.parse().map_err(|_| invalid()))
                .collect::<Result<Vec<_>, _>>()?;
            if closure.insert(State { stack, done }, cost).is_some() {
                return Err(CertificateError::DuplicateState(index + 5));
            }
        }
        Ok(Self {
            graph: graph.to_owned(),
            depth,
            cost,
            closure,
        })
    }
}

/// Checks a witness and the serialized closure below its SWAP count without searching for a schedule.
pub fn verify_oracle_certificate(
    graph: &IRGraph,
    depth: usize,
    witness: &[Step],
    certificate: &OracleCertificate,
) -> Result<(), CertificateError> {
    let cost = verify_swap_witness(graph, depth, witness).map_err(CertificateError::Witness)?;
    if certificate.depth != depth || certificate.graph != encode_graph(graph) {
        return Err(CertificateError::ModelMismatch);
    }
    if certificate.cost != cost {
        return Err(CertificateError::CostMismatch);
    }
    let closure = &certificate.closure;
    if cost == 0 {
        return if closure.is_empty() {
            Ok(())
        } else {
            Err(CertificateError::InvalidState)
        };
    }

    if closure.get(&State::initial(graph)) != Some(&0) {
        return Err(CertificateError::MissingInitialState);
    }
    for (state, &label) in closure {
        if label >= cost
            || state.stack.len() > depth
            || state.done.len() != graph.nodes.len()
            || graph.input_ids.iter().any(|&id| !state.done[id])
            || state.stack.iter().any(|&id| {
                graph
                    .nodes
                    .get(id)
                    .is_none_or(|node| !node.produces_value || !state.done[id])
            })
        {
            return Err(CertificateError::InvalidState);
        }
        if state.is_goal(graph) {
            return Err(CertificateError::GoalInClosure);
        }
    }

    for (state, &label) in closure {
        for (step, next) in state.successors(graph, depth) {
            let next_cost = label + step.cost();
            if next_cost < cost && closure.get(&next).is_none_or(|&known| known > next_cost) {
                return Err(CertificateError::MissingSuccessor);
            }
        }
    }
    Ok(())
}

pub fn encode_witness(steps: &[Step]) -> String {
    let mut text = String::new();
    for step in steps {
        match *step {
            Step::Swap(index) => writeln!(&mut text, "swap {index}").unwrap(),
            Step::Dup(index) => writeln!(&mut text, "dup {index}").unwrap(),
            Step::Pop => text.push_str("pop\n"),
            Step::Comp(id, variant) => {
                writeln!(&mut text, "comp {id} {}", u8::from(variant)).unwrap();
            }
        }
    }
    text
}

pub fn decode_witness(text: &str) -> Result<Vec<Step>, CertificateError> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let invalid = || CertificateError::MalformedLine(index + 1);
            let mut fields = line.split_ascii_whitespace();
            let parse = |field: &str| field.parse().map_err(|_| invalid());
            match (fields.next(), fields.next(), fields.next(), fields.next()) {
                (Some("swap"), Some(index), None, None) => Ok(Step::Swap(parse(index)?)),
                (Some("dup"), Some(index), None, None) => Ok(Step::Dup(parse(index)?)),
                (Some("pop"), None, None, None) => Ok(Step::Pop),
                (Some("comp"), Some(id), Some("0"), None) => Ok(Step::Comp(parse(id)?, false)),
                (Some("comp"), Some(id), Some("1"), None) => Ok(Step::Comp(parse(id)?, true)),
                _ => Err(invalid()),
            }
        })
        .collect()
}
