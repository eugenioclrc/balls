//! Random BALLS programs with the values a reference EVM evaluation expects.

use num_bigint::BigUint;

pub const PRELUDE_BALLS: &str = "extern XLOAD() stack(1, 1) reads(STORAGE)
extern XSTORE() stack(2, 0) reads(CONTROL_FLOW) writes(STORAGE)
extern XADD(k) stack(1, 1)
const SEVEN
fn LOAD(k) -> (v) { v = sload(k) }
fn STORE(k, v) { sstore(k, v) }
fn BUMP(k) { sstore(k, add(sload(k), 0x1)) }
fn MREAD(p) -> (v) { v = mload(p) }
fn MWRITE(p, v) { mstore(p, v) }
fn ADD3(a, b, c) -> (r) { r = add(a, add(b, c)) }
fn SUBR(a, b) -> (r) { r = sub(b, a) }
fn ADDK<k>(a) -> (r) { r = add(a, k) }
";

pub const PRELUDE_HUFF: &str = "#define constant SEVEN = 0x07
#define macro MAIN() = takes(0) returns(0) { stop }
#define macro XLOAD() = takes(1) returns(1) { sload }
#define macro XSTORE() = takes(2) returns(0) { sstore }
#define macro XADD(k) = takes(1) returns(1) { <k> add }
";

/// Names of the BALLS functions in [`PRELUDE_BALLS`].
pub const PRELUDE_FUNCTIONS: [&str; 8] = [
    "LOAD", "STORE", "BUMP", "MREAD", "MWRITE", "ADD3", "SUBR", "ADDK",
];

const OPS: [(&str, usize); 21] = [
    ("add", 2),
    ("mul", 2),
    ("sub", 2),
    ("diff", 2),
    ("div", 2),
    ("mod", 2),
    ("lt", 2),
    ("gt", 2),
    ("slt", 2),
    ("sgt", 2),
    ("eq", 2),
    ("iszero", 1),
    ("and", 2),
    ("or", 2),
    ("xor", 2),
    ("not", 1),
    ("shl", 2),
    ("shr", 2),
    ("addmod", 3),
    ("mulmod", 3),
    ("byte", 2),
];

const MAX_INPUTS: usize = 3;
const MAX_STATEMENTS: usize = 4;
const MAX_OUTPUTS: usize = 3;
const MAX_NESTING: usize = 2;
const OFFSETS: [u64; 3] = [0x00, 0x20, 0x40];
const ADDK_ARG: u64 = 5;

#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    /// [`PRELUDE_BALLS`] followed by the function `name`.
    pub source: String,
    /// `a1` first, which is the top of the stack.
    pub inputs: Vec<BigUint>,
    /// In declared order; the first ends on top of the stack.
    pub outputs: Vec<BigUint>,
    /// Keys 0, 1 and 2 at the end.
    pub storage: [BigUint; 3],
    pub transient: [BigUint; 3],
    /// Offsets 0x00, 0x20 and 0x40.
    pub memory: [BigUint; 3],
    pub msize: BigUint,
}

fn big(value: u64) -> BigUint {
    BigUint::from(value)
}

fn values() -> [BigUint; 11] {
    [
        big(0),
        big(1),
        big(2),
        big(3),
        big(0x1f),
        big(0xff),
        big(0x100),
        big(0x1234567890abcdef),
        (big(1) << 200u32) + big(7),
        big(1) << 255u32,
        modulus() - big(1),
    ]
}

fn modulus() -> BigUint {
    big(1) << 256u32
}

fn wrap(value: BigUint) -> BigUint {
    value % modulus()
}

fn small(value: &BigUint) -> Option<u64> {
    (value.bits() <= 64).then(|| value.iter_u64_digits().next().unwrap_or(0))
}

fn signed_less(a: &BigUint, b: &BigUint) -> bool {
    match (a.bit(255), b.bit(255)) {
        (true, false) => true,
        (false, true) => false,
        _ => a < b,
    }
}

fn flag(condition: bool) -> BigUint {
    big(u64::from(condition))
}

/// EVM semantics of `name` with the first argument on top of the stack.
fn apply(name: &str, args: &[BigUint]) -> BigUint {
    let zero = big(0);
    let arg = |i: usize| &args[i];
    match name {
        "add" => wrap(arg(0) + arg(1)),
        "mul" => wrap(arg(0) * arg(1)),
        "sub" | "diff" => wrap(arg(0) + modulus() - arg(1)),
        "div" if *arg(1) == zero => zero,
        "div" => arg(0) / arg(1),
        "mod" if *arg(1) == zero => zero,
        "mod" => arg(0) % arg(1),
        "lt" => flag(arg(0) < arg(1)),
        "gt" => flag(arg(0) > arg(1)),
        "slt" => flag(signed_less(arg(0), arg(1))),
        "sgt" => flag(signed_less(arg(1), arg(0))),
        "eq" => flag(arg(0) == arg(1)),
        "iszero" => flag(*arg(0) == zero),
        "and" => arg(0) & arg(1),
        "or" => arg(0) | arg(1),
        "xor" => arg(0) ^ arg(1),
        "not" => modulus() - big(1) - arg(0),
        "shl" => match small(arg(0)).filter(|&s| s < 256) {
            Some(shift) => wrap(arg(1) << shift),
            None => zero,
        },
        "shr" => match small(arg(0)).filter(|&s| s < 256) {
            Some(shift) => arg(1) >> shift,
            None => zero,
        },
        "addmod" if *arg(2) == zero => zero,
        "addmod" => (arg(0) + arg(1)) % arg(2),
        "mulmod" if *arg(2) == zero => zero,
        "mulmod" => (arg(0) * arg(1)) % arg(2),
        "byte" => match small(arg(0)).filter(|&i| i < 32) {
            Some(index) => (arg(1) >> (8 * (31 - index))) & big(0xff),
            None => zero,
        },
        other => unreachable!("unknown op {other}"),
    }
}

fn literal(value: &BigUint) -> String {
    format!("0x{value:x}")
}

struct Generator<'a> {
    choices: &'a [u8],
    next: usize,
    names: Vec<(String, BigUint)>,
    variables: usize,
    storage: [BigUint; 3],
    transient: [BigUint; 3],
    memory: [BigUint; 3],
    msize: BigUint,
}

type Expr = (String, BigUint);

impl Generator<'_> {
    /// The next choice modulo `n`, or 0 once the choices run out.
    fn pick(&mut self, n: usize) -> usize {
        let byte = self.choices.get(self.next).copied().unwrap_or(0);
        self.next += 1;
        usize::from(byte) % n
    }

    fn key(&mut self) -> usize {
        self.pick(3)
    }

    fn touch(&mut self, slot: usize) {
        let end = big(OFFSETS[slot] + 32);
        if end > self.msize {
            self.msize = end;
        }
    }

    fn atom(&mut self) -> Expr {
        match self.pick(3) {
            1 if !self.names.is_empty() => {
                let index = self.pick(self.names.len());
                self.names[index].clone()
            }
            2 => ("SEVEN".into(), big(7)),
            _ => {
                let value = values()[self.pick(11)].clone();
                (literal(&value), value)
            }
        }
    }

    fn call(&mut self, name: &str, arity: usize, depth: usize) -> (String, Vec<BigUint>) {
        let args: Vec<Expr> = (0..arity).map(|_| self.expr(depth - 1)).collect();
        let (text, values): (Vec<String>, Vec<BigUint>) = args.into_iter().unzip();
        (format!("{name}({})", text.join(", ")), values)
    }

    fn read(&mut self) -> Expr {
        match self.pick(6) {
            0 => {
                let key = self.key();
                (format!("sload(0x{key:x})"), self.storage[key].clone())
            }
            1 => {
                let key = self.key();
                (format!("tload(0x{key:x})"), self.transient[key].clone())
            }
            2 => self.memory_read("mload"),
            3 => ("msize()".into(), self.msize.clone()),
            4 => {
                let name = ["LOAD", "XLOAD"][self.pick(2)];
                let key = self.key();
                (format!("{name}(0x{key:x})"), self.storage[key].clone())
            }
            _ => self.memory_read("MREAD"),
        }
    }

    fn memory_read(&mut self, name: &str) -> Expr {
        let slot = self.key();
        self.touch(slot);
        (
            format!("{name}(0x{:x})", OFFSETS[slot]),
            self.memory[slot].clone(),
        )
    }

    fn helper(&mut self, depth: usize) -> Expr {
        match self.pick(4) {
            0 => {
                let (text, args) = self.call("ADD3", 3, depth);
                (text, wrap(&args[0] + &args[1] + &args[2]))
            }
            1 => {
                let (text, args) = self.call("SUBR", 2, depth);
                (text, apply("sub", &[args[1].clone(), args[0].clone()]))
            }
            choice => {
                let name = if choice == 2 { "ADDK" } else { "XADD" };
                let (text, args) = self.call("", 1, depth);
                let value = wrap(&args[0] + big(ADDK_ARG));
                (format!("{name}<0x{ADDK_ARG:x}>{text}"), value)
            }
        }
    }

    fn expr(&mut self, depth: usize) -> Expr {
        if depth == 0 {
            return self.atom();
        }
        match self.pick(4) {
            1 => {
                let (name, arity) = OPS[self.pick(OPS.len())];
                let (text, args) = self.call(name, arity, depth);
                (text, apply(name, &args))
            }
            2 => self.read(),
            3 => self.helper(depth),
            _ => self.atom(),
        }
    }

    fn bind(&mut self, name: String, value: BigUint) {
        match self
            .names
            .iter_mut()
            .find(|(existing, _)| *existing == name)
        {
            Some(entry) => entry.1 = value,
            None => self.names.push((name, value)),
        }
    }

    fn assign_new(&mut self) -> String {
        let (text, value) = self.expr(MAX_NESTING);
        self.variables += 1;
        let name = format!("v{}", self.variables);
        self.bind(name.clone(), value);
        format!("{name} = {text}")
    }

    fn unassigned_op(&mut self) -> String {
        let (name, arity) = OPS[self.pick(OPS.len())];
        self.call(name, arity, MAX_NESTING).0
    }

    fn store(&mut self, name: &str) -> String {
        let key = self.key();
        let (text, value) = self.expr(MAX_NESTING);
        self.storage[key] = value;
        format!("{name}(0x{key:x}, {text})")
    }

    fn memory_write(&mut self, name: &str) -> String {
        let slot = self.key();
        let (text, value) = self.expr(MAX_NESTING);
        self.touch(slot);
        self.memory[slot] = value;
        format!("{name}(0x{:x}, {text})", OFFSETS[slot])
    }

    fn statement(&mut self) -> String {
        match self.pick(8) {
            0 => self.assign_new(),
            1 => self.store("sstore"),
            2 => self.memory_write("mstore"),
            3 => {
                let key = self.key();
                let (text, value) = self.expr(MAX_NESTING);
                self.transient[key] = value;
                format!("tstore(0x{key:x}, {text})")
            }
            4 => {
                let name = ["STORE", "XSTORE"][self.pick(2)];
                self.store(name)
            }
            5 => self.memory_write("MWRITE"),
            6 => {
                let key = self.key();
                self.storage[key] = wrap(&self.storage[key] + big(1));
                format!("BUMP(0x{key:x})")
            }
            _ if self.pick(2) == 0 && !self.names.is_empty() => {
                let index = self.pick(self.names.len());
                let name = self.names[index].0.clone();
                let (text, value) = self.expr(MAX_NESTING);
                self.bind(name.clone(), value);
                format!("{name} = {text}")
            }
            _ => self.unassigned_op(),
        }
    }
}

/// Builds a function `name` from `choices` and evaluates it. Choice 0 is always the simplest
/// option, so an empty or zero vector gives an empty function.
pub fn build_case(name: &str, choices: &[u8]) -> Case {
    let zero = || [big(0), big(0), big(0)];
    let mut gen = Generator {
        choices,
        next: 0,
        names: Vec::new(),
        variables: 0,
        storage: zero(),
        transient: zero(),
        memory: zero(),
        msize: big(0),
    };
    let input_count = gen.pick(MAX_INPUTS + 1);
    let inputs: Vec<BigUint> = (0..input_count)
        .map(|_| values()[gen.pick(11)].clone())
        .collect();
    let input_names: Vec<String> = (1..=input_count).map(|i| format!("a{i}")).collect();
    for (input, value) in input_names.iter().zip(&inputs) {
        gen.bind(input.clone(), value.clone());
    }
    // Picked before the statements, which can use up the choices and leave only zeros.
    let requested_outputs = gen.pick(MAX_OUTPUTS + 1);
    let statement_count = gen.pick(MAX_STATEMENTS + 1);
    let statements: Vec<String> = (0..statement_count).map(|_| gen.statement()).collect();
    let output_count = if gen.names.is_empty() {
        0
    } else {
        requested_outputs
    };
    let (output_names, outputs): (Vec<String>, Vec<BigUint>) = (0..output_count)
        .map(|_| {
            let index = gen.pick(gen.names.len());
            gen.names[index].clone()
        })
        .unzip();

    let returns = if output_names.is_empty() {
        String::new()
    } else {
        format!(" -> ({})", output_names.join(", "))
    };
    let body: String = statements
        .iter()
        .map(|statement| format!("    {statement}\n"))
        .collect();
    let source = format!(
        "{PRELUDE_BALLS}fn {name}({}){returns} {{\n{body}}}\n",
        input_names.join(", ")
    );
    Case {
        name: name.into(),
        source,
        inputs,
        outputs,
        storage: gen.storage,
        transient: gen.transient,
        memory: gen.memory,
        msize: gen.msize,
    }
}
