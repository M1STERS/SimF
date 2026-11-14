//! Formulas compiled for evaluation, with derivatives by reverse-mode automatic
//! differentiation.

use std::collections::HashMap;

use crate::expr::{BinaryOp, Comparison, Expr, Input, LogicOp};
use crate::functions::{Builtin, pow_partials};

/// A folded formula compiled into a flat list of operations, each reading the results
/// of earlier ones. One pass forward gives the value; one pass back gives the partial
/// derivatives with respect to every input at once, whatever their number.
///
/// Derivatives follow the rules of calculus where they exist. Elsewhere:
/// - Functions that step (`floor`, `ceil`, `int`, `round`, `sgn`) and comparisons have
///   a derivative of 0.
/// - A condition contributes nothing itself: the derivative is that of the branch
///   taken.
/// - At a kink the derivative is a one-sided one: `abs` takes the slope of its right
///   side at 0, `min` and `max` follow their first argument on a tie, and `limit`
///   follows `x` when it equals a bound.
#[derive(Debug, Clone)]
pub struct Tape {
    inputs: Vec<Input>,
    ops: Vec<Op>,
    /// The operations each [`Op::Call`] reads, in order.
    arguments: Vec<usize>,
    root: usize,
    affine: bool,
}

/// Scratch memory for evaluating a [`Tape`], kept between evaluations so they do not
/// allocate.
#[derive(Debug, Clone, Default)]
pub struct Workspace {
    values: Vec<f64>,
    adjoints: Vec<f64>,
    arguments: Vec<f64>,
    partials: Vec<f64>,
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Constant(f64),
    Input(usize),
    Neg(usize),
    Binary(BinaryOp, usize, usize),
    Compare(Comparison, usize, usize),
    Logic(LogicOp, usize, usize),
    Not(usize),
    Select(usize, usize, usize),
    /// A function, its first argument's place in [`Tape::arguments`], and their number.
    Call(Builtin, usize, usize),
}

/// How an operation depends on the unknowns of the circuit (voltages and currents).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    /// Not at all: a number, or a function of time and states only.
    Constant,
    /// Linearly.
    Affine,
    /// Otherwise.
    Nonlinear,
}

impl Tape {
    /// Compiles a folded formula. Its inputs are those of [`Expr::inputs`], in the same
    /// order. A formula with names that were not folded is an error.
    pub fn compile(expr: &Expr) -> Result<Tape, String> {
        let inputs = expr.inputs();
        let mut compiler = Compiler {
            inputs: &inputs,
            places: HashMap::new(),
            ops: Vec::new(),
            classes: Vec::new(),
            arguments: Vec::new(),
        };
        let root = compiler.emit(expr)?;
        let affine = compiler.classes[root] != Class::Nonlinear;
        Ok(Tape {
            ops: compiler.ops,
            arguments: compiler.arguments,
            inputs,
            root,
            affine,
        })
    }

    /// The circuit quantities the formula reads, in the order the values passed to
    /// [`value`](Tape::value) and [`gradient`](Tape::gradient) follow.
    pub fn inputs(&self) -> &[Input] {
        &self.inputs
    }

    /// Whether the formula is linear in the circuit's unknowns (voltages and
    /// currents). Time and states may enter it in any way, since they are constant
    /// while a time point is solved.
    pub fn is_affine(&self) -> bool {
        self.affine
    }

    /// The formula's value for the given values of its inputs.
    pub fn value(&self, inputs: &[f64], work: &mut Workspace) -> f64 {
        self.forward(inputs, work);
        work.values[self.root]
    }

    /// The formula's value, and its partial derivative with respect to each input in
    /// `gradient`.
    pub fn gradient(&self, inputs: &[f64], work: &mut Workspace, gradient: &mut [f64]) -> f64 {
        self.forward(inputs, work);
        gradient.fill(0.0);
        let Workspace {
            values,
            adjoints,
            arguments,
            partials,
        } = work;
        adjoints.clear();
        adjoints.resize(self.ops.len(), 0.0);
        adjoints[self.root] = 1.0;
        for (i, op) in self.ops.iter().enumerate().rev() {
            let a = adjoints[i];
            // Nothing to pass on; skipping also avoids 0·∞.
            if a == 0.0 {
                continue;
            }
            match *op {
                Op::Constant(_) | Op::Compare(..) | Op::Logic(..) | Op::Not(_) => {}
                Op::Input(k) => gradient[k] += a,
                Op::Neg(x) => adjoints[x] -= a,
                Op::Binary(op, l, r) => {
                    let (x, y) = (values[l], values[r]);
                    let (dl, dr) = match op {
                        BinaryOp::Add => (1.0, 1.0),
                        BinaryOp::Sub => (1.0, -1.0),
                        BinaryOp::Mul => (y, x),
                        BinaryOp::Div => (1.0 / y, -values[i] / y),
                        BinaryOp::Pow => pow_partials(x, y, values[i]),
                    };
                    adjoints[l] += a * dl;
                    adjoints[r] += a * dr;
                }
                Op::Select(c, yes, no) => {
                    if values[c] != 0.0 {
                        adjoints[yes] += a;
                    } else {
                        adjoints[no] += a;
                    }
                }
                Op::Call(f, start, count) => {
                    let places = &self.arguments[start..start + count];
                    arguments.clear();
                    arguments.extend(places.iter().map(|&k| values[k]));
                    partials.clear();
                    partials.resize(count, 0.0);
                    f.partials(arguments, values[i], partials);
                    for (&k, &d) in places.iter().zip(partials.iter()) {
                        adjoints[k] += a * d;
                    }
                }
            }
        }
        values[self.root]
    }

    fn forward(&self, inputs: &[f64], work: &mut Workspace) {
        assert_eq!(
            inputs.len(),
            self.inputs.len(),
            "the formula reads {} inputs",
            self.inputs.len()
        );
        let Workspace {
            values, arguments, ..
        } = work;
        values.clear();
        for op in &self.ops {
            let value = match *op {
                Op::Constant(v) => v,
                Op::Input(k) => inputs[k],
                Op::Neg(x) => -values[x],
                Op::Binary(op, l, r) => op.apply(values[l], values[r]),
                Op::Compare(op, l, r) => f64::from(u8::from(op.holds(values[l], values[r]))),
                Op::Logic(op, l, r) => op.apply(values[l], values[r]),
                Op::Not(x) => f64::from(u8::from(values[x] == 0.0)),
                Op::Select(c, yes, no) => {
                    if values[c] != 0.0 {
                        values[yes]
                    } else {
                        values[no]
                    }
                }
                Op::Call(f, start, count) => {
                    arguments.clear();
                    arguments.extend(
                        self.arguments[start..start + count]
                            .iter()
                            .map(|&k| values[k]),
                    );
                    f.value(arguments)
                }
            };
            values.push(value);
        }
    }
}

struct Compiler<'a> {
    inputs: &'a [Input],
    /// The operation that reads each input, so that it is read once.
    places: HashMap<usize, usize>,
    ops: Vec<Op>,
    classes: Vec<Class>,
    arguments: Vec<usize>,
}

impl Compiler<'_> {
    fn push(&mut self, op: Op, class: Class) -> usize {
        self.ops.push(op);
        self.classes.push(class);
        self.ops.len() - 1
    }

    fn emit(&mut self, expr: &Expr) -> Result<usize, String> {
        Ok(match expr {
            Expr::Number(v) => self.push(Op::Constant(*v), Class::Constant),
            Expr::Input(input) => {
                let k = self
                    .inputs
                    .iter()
                    .position(|i| i == input)
                    .expect("inputs come from the same expression");
                if let Some(&place) = self.places.get(&k) {
                    return Ok(place);
                }
                let class = if input.is_unknown() {
                    Class::Affine
                } else {
                    Class::Constant
                };
                let place = self.push(Op::Input(k), class);
                self.places.insert(k, place);
                place
            }
            Expr::Neg(x) => {
                let x = self.emit(x)?;
                self.push(Op::Neg(x), self.classes[x])
            }
            Expr::Binary(op, l, r) => {
                let (l, r) = (self.emit(l)?, self.emit(r)?);
                let (cl, cr) = (self.classes[l], self.classes[r]);
                let class = match op {
                    BinaryOp::Add | BinaryOp::Sub => cl.max(cr),
                    BinaryOp::Mul if cl == Class::Constant => cr,
                    BinaryOp::Mul if cr == Class::Constant => cl,
                    BinaryOp::Div if cr == Class::Constant => cl,
                    _ if cl == Class::Constant && cr == Class::Constant => Class::Constant,
                    _ => Class::Nonlinear,
                };
                self.push(Op::Binary(*op, l, r), class)
            }
            Expr::Compare(op, l, r) => {
                let (l, r) = (self.emit(l)?, self.emit(r)?);
                let class = if self.classes[l].max(self.classes[r]) == Class::Constant {
                    Class::Constant
                } else {
                    Class::Nonlinear
                };
                self.push(Op::Compare(*op, l, r), class)
            }
            Expr::Logic(op, l, r) => {
                let (l, r) = (self.emit(l)?, self.emit(r)?);
                let class = if self.classes[l].max(self.classes[r]) == Class::Constant {
                    Class::Constant
                } else {
                    Class::Nonlinear
                };
                self.push(Op::Logic(*op, l, r), class)
            }
            Expr::Not(x) => {
                let x = self.emit(x)?;
                let class = if self.classes[x] == Class::Constant {
                    Class::Constant
                } else {
                    Class::Nonlinear
                };
                self.push(Op::Not(x), class)
            }
            Expr::Conditional(c, yes, no) => {
                let (c, yes, no) = (self.emit(c)?, self.emit(yes)?, self.emit(no)?);
                // A condition of time and states only switches between two formulas.
                let class = if self.classes[c] == Class::Constant {
                    self.classes[yes].max(self.classes[no])
                } else {
                    Class::Nonlinear
                };
                self.push(Op::Select(c, yes, no), class)
            }
            Expr::Builtin(f, arguments) => {
                let mut places = Vec::with_capacity(arguments.len());
                for a in arguments {
                    places.push(self.emit(a)?);
                }
                let class = if places.iter().all(|&k| self.classes[k] == Class::Constant) {
                    Class::Constant
                } else {
                    Class::Nonlinear
                };
                let start = self.arguments.len();
                self.arguments.extend_from_slice(&places);
                self.push(Op::Call(*f, start, places.len()), class)
            }
            Expr::Name(name) => return Err(format!("`{name}` was not resolved")),
            Expr::Voltage(..) | Expr::Current(_) | Expr::Call(..) => {
                return Err("the formula was not folded".into());
            }
        })
    }
}
