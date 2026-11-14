//! The expression tree.

use crate::functions::Builtin;

/// A quantity of the circuit that a formula reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    /// The voltage of a node to ground, `V(a)`. The name is as written.
    Voltage(String),
    /// The current of a device that has a branch current, `I(V1)`.
    Current(String),
    /// The simulation time in seconds: 0 outside a transient.
    Time,
    /// A state variable of a component, by its lowercased name.
    State(String),
}

impl Input {
    /// Whether the input is an unknown of the circuit's equations: a voltage or a
    /// current. A formula's derivatives with respect to unknowns go into the matrix; time
    /// and states are constant while one time point is solved.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Input::Voltage(_) | Input::Current(_))
    }
}

/// An arithmetic operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `**`
    Pow,
}

/// A boolean operator between comparisons, which gives 1 or 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicOp {
    /// `&` (also `&&`)
    And,
    /// `|` (also `||`)
    Or,
}

impl LogicOp {
    pub(crate) fn apply(self, a: f64, b: f64) -> f64 {
        let (a, b) = (a != 0.0, b != 0.0);
        f64::from(u8::from(match self {
            LogicOp::And => a && b,
            LogicOp::Or => a || b,
        }))
    }

    pub(crate) fn symbol(self) -> &'static str {
        match self {
            LogicOp::And => "&",
            LogicOp::Or => "|",
        }
    }
}

/// A comparison, which gives 1 when it holds and 0 when it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `==`
    Eq,
    /// `!=`
    Ne,
}

impl Comparison {
    /// Whether `a` compares with `b` this way.
    pub fn holds(self, a: f64, b: f64) -> bool {
        match self {
            Comparison::Lt => a < b,
            Comparison::Le => a <= b,
            Comparison::Gt => a > b,
            Comparison::Ge => a >= b,
            Comparison::Eq => a == b,
            Comparison::Ne => a != b,
        }
    }
}

impl BinaryOp {
    /// The operator's value. Division by zero and a negative number raised to a
    /// non-integer power are not reported here: they give infinities and NaN.
    pub(crate) fn apply(self, a: f64, b: f64) -> f64 {
        match self {
            BinaryOp::Add => a + b,
            BinaryOp::Sub => a - b,
            BinaryOp::Mul => a * b,
            BinaryOp::Div => a / b,
            BinaryOp::Pow => a.powf(b),
        }
    }
}

/// An expression. [`parse`](crate::parse) gives it with names as written;
/// [`fold`](crate::fold) resolves them, after which it only contains numbers,
/// [`Input`]s, operators and built-in functions.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// A number.
    Number(f64),
    /// A name not resolved yet: a parameter, `pi`, `e`, `time`, a state, or an argument
    /// of a user function.
    Name(String),
    /// `V(a)`, or `V(a, b)` with the second node, as written.
    Voltage(String, Option<String>),
    /// `I(device)`, as written.
    Current(String),
    /// A circuit quantity, once folded.
    Input(Input),
    /// `-x`
    Neg(Box<Expr>),
    /// `a op b`
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    /// `a < b` and the other comparisons.
    Compare(Comparison, Box<Expr>, Box<Expr>),
    /// `a & b` or `a | b`, between comparisons.
    Logic(LogicOp, Box<Expr>, Box<Expr>),
    /// `!a`, of a comparison.
    Not(Box<Expr>),
    /// `condition ? then : otherwise`, also written `if(condition, then, otherwise)`.
    Conditional(Box<Expr>, Box<Expr>, Box<Expr>),
    /// A call of a function by name, as written; unresolved.
    Call(String, Vec<Expr>),
    /// A call of a built-in function, once folded.
    Builtin(Builtin, Vec<Expr>),
}

impl Expr {
    /// The value of a folded expression, given the values of its inputs. A name that
    /// was not folded is NaN. Conditions are true when they are not 0.
    pub fn value(&self, input: &mut dyn FnMut(&Input) -> f64) -> f64 {
        match self {
            Expr::Number(v) => *v,
            Expr::Input(i) => input(i),
            Expr::Name(_) | Expr::Voltage(..) | Expr::Current(_) | Expr::Call(..) => f64::NAN,
            Expr::Neg(x) => -x.value(input),
            Expr::Binary(op, a, b) => {
                let a = a.value(input);
                op.apply(a, b.value(input))
            }
            Expr::Compare(op, a, b) => {
                let a = a.value(input);
                f64::from(u8::from(op.holds(a, b.value(input))))
            }
            Expr::Logic(op, a, b) => {
                let a = a.value(input);
                op.apply(a, b.value(input))
            }
            Expr::Not(x) => f64::from(u8::from(x.value(input) == 0.0)),
            Expr::Conditional(c, yes, no) => {
                if c.value(input) != 0.0 {
                    yes.value(input)
                } else {
                    no.value(input)
                }
            }
            Expr::Builtin(f, arguments) => {
                let values: Vec<f64> = arguments.iter().map(|a| a.value(input)).collect();
                f.value(&values)
            }
        }
    }

    /// Calls `f` on every circuit quantity of a folded expression, which may change it:
    /// to rename the nodes and devices of a subcircuit instance, for example.
    pub fn rename_inputs(&mut self, f: &mut dyn FnMut(&mut Input)) {
        match self {
            Expr::Input(i) => f(i),
            Expr::Number(_) | Expr::Name(_) | Expr::Voltage(..) | Expr::Current(_) => {}
            Expr::Neg(x) | Expr::Not(x) => x.rename_inputs(f),
            Expr::Binary(_, a, b) | Expr::Compare(_, a, b) | Expr::Logic(_, a, b) => {
                a.rename_inputs(f);
                b.rename_inputs(f);
            }
            Expr::Conditional(c, a, b) => {
                c.rename_inputs(f);
                a.rename_inputs(f);
                b.rename_inputs(f);
            }
            Expr::Call(_, arguments) | Expr::Builtin(_, arguments) => {
                for a in arguments {
                    a.rename_inputs(f);
                }
            }
        }
    }

    /// The circuit quantities a folded expression reads, sorted, each once.
    pub fn inputs(&self) -> Vec<Input> {
        let mut out = Vec::new();
        self.collect_inputs(&mut out);
        out.sort();
        out.dedup();
        out
    }

    fn collect_inputs(&self, out: &mut Vec<Input>) {
        match self {
            Expr::Input(i) => out.push(i.clone()),
            Expr::Number(_) | Expr::Name(_) | Expr::Voltage(..) | Expr::Current(_) => {}
            Expr::Neg(x) | Expr::Not(x) => x.collect_inputs(out),
            Expr::Binary(_, a, b) | Expr::Compare(_, a, b) | Expr::Logic(_, a, b) => {
                a.collect_inputs(out);
                b.collect_inputs(out);
            }
            Expr::Conditional(c, a, b) => {
                c.collect_inputs(out);
                a.collect_inputs(out);
                b.collect_inputs(out);
            }
            Expr::Call(_, arguments) | Expr::Builtin(_, arguments) => {
                for a in arguments {
                    a.collect_inputs(out);
                }
            }
        }
    }
}
