//! Resolving the names of an expression and computing its constant parts.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::expr::{BinaryOp, Expr, Input};
use crate::functions::{Arity, Builtin};
use crate::parse::parse;
use crate::random::{Draws, MAX_DEPTH, TERM_WORK};

/// The names an expression can use, in the scope it is written in.
pub trait Names {
    /// The value of the parameter `name`: `Ok(None)` if it is not defined, `Err` if its
    /// own definition cannot be evaluated.
    fn parameter(&self, name: &str) -> Result<Option<f64>, String>;

    /// The user function `name` (lowercased), with the scope its body's names are looked
    /// up in: the one where it is defined. `None` if there is none.
    fn function(&self, _name: &str) -> Option<(&Function, &dyn Names)> {
        None
    }
}

/// The names of the built-in functions, which a user function cannot take.
const RANDOM: [&str; 7] = ["flat", "gauss", "mc", "aunif", "unif", "agauss", "limit"];

/// Whether `name` (in any case) is a built-in function: `if`, a Monte Carlo function, or
/// one of the functions listed with the language. `V` and `I` are not: they read the
/// circuit.
pub fn is_function(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "if" || RANDOM.contains(&lower.as_str()) || Builtin::find(&lower).is_some()
}

/// A user-defined function (`.func name(arguments) {expression}`). A call is replaced by
/// the body, with the arguments in place of their names; other names in the body are
/// those of the scope where the function is defined. Random functions in the body draw
/// at each call.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    name: String,
    /// The arguments' names, lowercased.
    arguments: Vec<String>,
    body: Expr,
}

impl Function {
    /// The function `name(arguments) = body`.
    pub fn new(name: &str, arguments: &[String], body: &str) -> Result<Function, String> {
        let lower = name.to_ascii_lowercase();
        let valid = |n: &str| {
            n.chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
                && n.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$'))
        };
        if !valid(name) {
            return Err(format!("`{name}` is not a valid function name"));
        }
        if Builtin::find(&lower).is_some()
            || RANDOM.contains(&lower.as_str())
            || matches!(lower.as_str(), "if" | "v" | "i")
        {
            return Err(format!("`{name}` is a built-in function"));
        }
        let mut seen: Vec<String> = Vec::new();
        for argument in arguments {
            if !valid(argument) {
                return Err(format!("`{argument}` is not a valid argument name"));
            }
            let key = argument.to_ascii_lowercase();
            if seen.contains(&key) {
                return Err(format!("the argument `{argument}` appears twice"));
            }
            seen.push(key);
        }
        Ok(Function {
            name: name.to_string(),
            arguments: seen,
            body: parse(body)?,
        })
    }

    /// The name as written.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A scope of parameters given by value, with lowercased names. Mostly for tests.
impl Names for HashMap<String, f64> {
    fn parameter(&self, name: &str) -> Result<Option<f64>, String> {
        Ok(self.get(&name.to_ascii_lowercase()).copied())
    }
}

/// What an expression is for, which decides what it may read.
#[derive(Debug, Clone, Copy)]
pub enum Kind<'a> {
    /// A parameter value: `.param`, `{...}` in a line, an override. It must come out as
    /// a number.
    Parameter,
    /// A formula of a behavioral source or a component. It may also read `V(...)`,
    /// `I(...)`, `time`, and the state variables named in `states` (lowercased).
    Formula {
        /// The state variables the formula may read.
        states: &'a [String],
    },
}

/// Evaluates the parameter expression `text`. Names are looked up in `names`, and
/// random functions take their numbers from `draws`.
pub fn evaluate(text: &str, names: &dyn Names, draws: &Draws) -> Result<f64, String> {
    // A parameter read by another is evaluated inside it: its own calls take stack, too.
    let _deeper = draws.descend(2)?;
    let folded = fold(&parse(text)?, names, draws, Kind::Parameter)?;
    match folded {
        Expr::Number(value) if value.is_finite() => Ok(value),
        Expr::Number(value) => Err(format!("the result is not a finite number ({value})")),
        _ => Err("the expression does not reduce to a number".into()),
    }
}

/// How many levels a formula that is kept may have: less than while it is worked out, since
/// it is copied and dropped on any thread, whose stack may be of 1 MB.
const MAX_HEIGHT: usize = 700;

/// Folds the formula `text`, which may read the circuit (see [`Kind::Formula`]).
/// Parameters, random functions and constant parts become numbers; what depends on the
/// circuit is kept, as [`Input`]s.
pub fn formula(
    text: &str,
    names: &dyn Names,
    draws: &Draws,
    states: &[String],
) -> Result<Expr, String> {
    let _deeper = draws.descend(MAX_DEPTH - MAX_HEIGHT)?;
    let folded = fold(&parse(text)?, names, draws, Kind::Formula { states })?;
    if let Some(value) = first_non_finite(&folded) {
        return Err(format!(
            "part of the formula is not a finite number ({value})"
        ));
    }
    Ok(folded)
}

/// The first number in `expr` that is not finite.
fn first_non_finite(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(v) => (!v.is_finite()).then_some(*v),
        Expr::Neg(x) | Expr::Not(x) => first_non_finite(x),
        Expr::Binary(_, a, b) | Expr::Compare(_, a, b) | Expr::Logic(_, a, b) => {
            first_non_finite(a).or_else(|| first_non_finite(b))
        }
        Expr::Conditional(c, a, b) => first_non_finite(c)
            .or_else(|| first_non_finite(a))
            .or_else(|| first_non_finite(b)),
        Expr::Call(_, arguments) | Expr::Builtin(_, arguments) => {
            arguments.iter().find_map(first_non_finite)
        }
        Expr::Name(_) | Expr::Voltage(..) | Expr::Current(_) | Expr::Input(_) => None,
    }
}

/// Resolves the names of `expr` and computes its constant parts. Parameters become
/// their values, and random functions draw their numbers from `draws`, in the order
/// they are written (both branches of a condition draw).
pub fn fold(expr: &Expr, names: &dyn Names, draws: &Draws, kind: Kind<'_>) -> Result<Expr, String> {
    Folder {
        draws,
        kind,
        frames: RefCell::new(Vec::new()),
    }
    .fold(expr, names)
}

/// The work of folding or copying the term `expr`, without those inside it: its names are
/// copied.
fn work(expr: &Expr) -> u64 {
    let names = match expr {
        Expr::Name(name) | Expr::Current(name) | Expr::Call(name, _) => name.len(),
        Expr::Voltage(a, b) => a.len() + b.as_ref().map_or(0, String::len),
        Expr::Input(Input::Voltage(name) | Input::Current(name) | Input::State(name)) => name.len(),
        _ => 0,
    };
    TERM_WORK + names as u64
}

struct Folder<'a> {
    draws: &'a Draws,
    kind: Kind<'a>,
    /// The user functions being expanded, innermost last, with their arguments by name.
    /// A body sees only the arguments of its own call.
    frames: RefCell<Vec<(String, HashMap<String, Expr>)>>,
}

impl Folder<'_> {
    fn fold(&self, expr: &Expr, names: &dyn Names) -> Result<Expr, String> {
        self.draws.spend(work(expr))?;
        let _deeper = self.draws.descend(1)?;
        Ok(match expr {
            Expr::Number(v) => Expr::Number(*v),
            Expr::Input(i) => Expr::Input(i.clone()),
            Expr::Name(name) => self.name(name, names)?,
            Expr::Voltage(a, b) => match (self.kind, b) {
                (Kind::Formula { .. }, None) => Expr::Input(Input::Voltage(a.clone())),
                (Kind::Formula { .. }, Some(b)) => Expr::Binary(
                    BinaryOp::Sub,
                    Box::new(Expr::Input(Input::Voltage(a.clone()))),
                    Box::new(Expr::Input(Input::Voltage(b.clone()))),
                ),
                (Kind::Parameter, _) => {
                    let written = match b {
                        Some(b) => format!("V({a}, {b})"),
                        None => format!("V({a})"),
                    };
                    return Err(format!(
                        "`{written}` is a voltage of the circuit; it can only be used in behavioral sources and components"
                    ));
                }
            },
            Expr::Current(device) => match self.kind {
                Kind::Formula { .. } => Expr::Input(Input::Current(device.clone())),
                Kind::Parameter => {
                    return Err(format!(
                        "`I({device})` is a current of the circuit; it can only be used in behavioral sources and components"
                    ));
                }
            },
            Expr::Neg(x) => match self.fold(x, names)? {
                Expr::Number(v) => Expr::Number(-v),
                other => Expr::Neg(Box::new(other)),
            },
            Expr::Binary(op, a, b) => {
                let a = self.fold(a, names)?;
                let b = self.fold(b, names)?;
                match (&a, &b) {
                    (Expr::Number(x), Expr::Number(y)) => Expr::Number(constant(*op, *x, *y)?),
                    (_, Expr::Number(y)) if *op == BinaryOp::Div && *y == 0.0 => {
                        return Err("division by zero".into());
                    }
                    _ => Expr::Binary(*op, Box::new(a), Box::new(b)),
                }
            }
            Expr::Compare(op, a, b) => {
                let a = self.fold(a, names)?;
                let b = self.fold(b, names)?;
                match (&a, &b) {
                    (Expr::Number(x), Expr::Number(y)) => {
                        Expr::Number(f64::from(u8::from(op.holds(*x, *y))))
                    }
                    _ => Expr::Compare(*op, Box::new(a), Box::new(b)),
                }
            }
            Expr::Logic(op, a, b) => {
                boolean(a, op.symbol())?;
                boolean(b, op.symbol())?;
                let a = self.fold(a, names)?;
                let b = self.fold(b, names)?;
                match (&a, &b) {
                    (Expr::Number(x), Expr::Number(y)) => Expr::Number(op.apply(*x, *y)),
                    _ => Expr::Logic(*op, Box::new(a), Box::new(b)),
                }
            }
            Expr::Not(x) => {
                boolean(x, "!")?;
                match self.fold(x, names)? {
                    Expr::Number(v) => Expr::Number(f64::from(u8::from(v == 0.0))),
                    other => Expr::Not(Box::new(other)),
                }
            }
            Expr::Conditional(c, yes, no) => self.conditional(c, yes, no, names)?,
            Expr::Call(name, arguments) => self.call(name, arguments, names)?,
            Expr::Builtin(f, arguments) => {
                let arguments = arguments
                    .iter()
                    .map(|a| self.fold(a, names))
                    .collect::<Result<_, _>>()?;
                self.builtin(*f, arguments)?
            }
        })
    }

    /// Counts the terms of `expr` as work and its height as depth, as folding it would.
    fn measure(&self, expr: &Expr) -> Result<(), String> {
        self.draws.spend(work(expr))?;
        let _deeper = self.draws.descend(1)?;
        match expr {
            Expr::Number(_)
            | Expr::Name(_)
            | Expr::Voltage(..)
            | Expr::Current(_)
            | Expr::Input(_) => Ok(()),
            Expr::Neg(x) | Expr::Not(x) => self.measure(x),
            Expr::Binary(_, a, b) | Expr::Compare(_, a, b) | Expr::Logic(_, a, b) => {
                self.measure(a)?;
                self.measure(b)
            }
            Expr::Conditional(c, a, b) => {
                self.measure(c)?;
                self.measure(a)?;
                self.measure(b)
            }
            Expr::Call(_, arguments) | Expr::Builtin(_, arguments) => {
                arguments.iter().try_for_each(|a| self.measure(a))
            }
        }
    }

    fn name(&self, name: &str, names: &dyn Names) -> Result<Expr, String> {
        if let Some((_, arguments)) = self.frames.borrow().last()
            && let Some(value) = arguments.get(&name.to_ascii_lowercase())
        {
            // A body that writes its argument twice doubles it, and may deepen it.
            self.measure(value)?;
            return Ok(value.clone());
        }
        if let Some(value) = names.parameter(name)? {
            return Ok(Expr::Number(value));
        }
        let lower = name.to_ascii_lowercase();
        if let Kind::Formula { states } = self.kind {
            if lower == "time" {
                return Ok(Expr::Input(Input::Time));
            }
            if states.contains(&lower) {
                return Ok(Expr::Input(Input::State(lower)));
            }
        }
        match lower.as_str() {
            "pi" => Ok(Expr::Number(std::f64::consts::PI)),
            "e" => Ok(Expr::Number(std::f64::consts::E)),
            "time" => Err(
                "`time` is the simulation time; it can only be used in behavioral sources and components"
                    .into(),
            ),
            _ => Err(format!("the parameter `{name}` is not defined")),
        }
    }

    /// `c ? yes : no`. Both branches are folded, so random functions in the branch not
    /// taken still draw their numbers.
    fn conditional(
        &self,
        c: &Expr,
        yes: &Expr,
        no: &Expr,
        names: &dyn Names,
    ) -> Result<Expr, String> {
        let c = self.fold(c, names)?;
        let yes = self.fold(yes, names)?;
        let no = self.fold(no, names)?;
        choose(c, yes, no)
    }

    fn call(&self, name: &str, arguments: &[Expr], names: &dyn Names) -> Result<Expr, String> {
        let lower = name.to_ascii_lowercase();
        let arguments = arguments
            .iter()
            .map(|a| self.fold(a, names))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some((function, home)) = names.function(&lower) {
            return self.user(name, function, home, arguments);
        }
        let count = arguments.len();
        let wrong_count = |expected: usize| {
            Err(format!(
                "`{name}` takes {expected} argument{}, got {count}",
                if expected == 1 { "" } else { "s" },
            ))
        };
        match (lower.as_str(), count) {
            ("if", 3) => {
                let mut arguments = arguments.into_iter();
                let (c, yes, no) = (
                    arguments.next().unwrap_or(Expr::Number(0.0)),
                    arguments.next().unwrap_or(Expr::Number(0.0)),
                    arguments.next().unwrap_or(Expr::Number(0.0)),
                );
                return choose(c, yes, no);
            }
            ("if", _) => return wrong_count(3),
            ("limit", 3) => return self.builtin(Builtin::Limit, arguments),
            ("limit", 2) => {}
            ("limit", _) => {
                return Err(format!(
                    "`{name}` takes 2 arguments (ngspice's random limit) or 3 (a clamp), got {count}"
                ));
            }
            _ => {}
        }
        if let Some(value) = self.random(name, &lower, &arguments)? {
            return Ok(Expr::Number(value));
        }
        let Some(f) = Builtin::find(&lower) else {
            return Err(format!("`{name}` is not a known function"));
        };
        match f.arity() {
            Arity::Exactly(n) if n != count => return wrong_count(n),
            Arity::Exactly(_) => {}
            Arity::Table => check_table(name, &arguments)?,
        }
        self.builtin(f, arguments)
    }

    /// A built-in function: computed now if its arguments are numbers.
    fn builtin(&self, f: Builtin, arguments: Vec<Expr>) -> Result<Expr, String> {
        let numbers: Option<Vec<f64>> = arguments
            .iter()
            .map(|a| match a {
                Expr::Number(v) => Some(*v),
                _ => None,
            })
            .collect();
        Ok(match numbers {
            Some(values) => Expr::Number(f.value(&values)),
            None => Expr::Builtin(f, arguments),
        })
    }

    /// A Monte Carlo function, drawn now: `Ok(None)` if `lower` is not one. Each call
    /// draws new numbers.
    /// A call of a user function: its body, folded in the scope where it is defined,
    /// with the call's arguments in place of their names.
    fn user(
        &self,
        name: &str,
        function: &Function,
        home: &dyn Names,
        arguments: Vec<Expr>,
    ) -> Result<Expr, String> {
        let expected = function.arguments.len();
        if arguments.len() != expected {
            return Err(format!(
                "`{name}` takes {expected} argument{}, got {}",
                if expected == 1 { "" } else { "s" },
                arguments.len()
            ));
        }
        let key = name.to_ascii_lowercase();
        if self.frames.borrow().iter().any(|(f, _)| *f == key) {
            return Err(format!("`{name}` calls itself"));
        }
        let bound = function.arguments.iter().cloned().zip(arguments).collect();
        self.frames.borrow_mut().push((key, bound));
        let body = self.fold(&function.body, home);
        self.frames.borrow_mut().pop();
        body.map_err(|e| {
            if e.contains("calls itself") {
                e
            } else {
                format!("in `{name}`: {e}")
            }
        })
    }

    fn random(&self, name: &str, lower: &str, arguments: &[Expr]) -> Result<Option<f64>, String> {
        if !RANDOM.contains(&lower) {
            return Ok(None);
        }
        let mut values = Vec::with_capacity(arguments.len());
        for a in arguments {
            match a {
                Expr::Number(v) => values.push(*v),
                _ => {
                    return Err(format!(
                        "`{name}` needs arguments that do not depend on the circuit: its value is drawn once, when the netlist is read"
                    ));
                }
            }
        }
        let draws = self.draws;
        let count = values.len();
        let wrong_count = |expected: usize| {
            Err(format!(
                "`{name}` takes {expected} argument{}, got {count}",
                if expected == 1 { "" } else { "s" },
            ))
        };
        // `sig` divides the variation of a Gaussian function.
        let sigma = |sig: f64| {
            if sig == 0.0 {
                Err(format!("`{name}`: sigma must not be zero"))
            } else {
                Ok(sig)
            }
        };
        let value = match (lower, values.as_slice()) {
            // LTspice's:
            ("flat", [x]) => x * draws.symmetric(),
            ("mc", [x, tol]) => x * (1.0 + tol * draws.symmetric()),
            // ngspice's and HSPICE's:
            ("aunif", [nom, avar]) => nom + avar * draws.symmetric(),
            ("unif", [nom, rvar]) => nom + nom * rvar * draws.symmetric(),
            ("agauss", [nom, avar, sig]) => nom + avar / sigma(*sig)? * draws.normal(),
            ("flat", _) => return wrong_count(1),
            ("mc" | "aunif" | "unif", _) => return wrong_count(2),
            ("agauss", _) => return wrong_count(3),
            // In both families, told apart by the number of arguments:
            ("gauss", [x]) => x * draws.normal(),
            ("gauss", [nom, rvar, sig]) => nom + nom * rvar / sigma(*sig)? * draws.normal(),
            ("gauss", _) => {
                return Err(format!(
                    "`{name}` takes 1 argument (LTspice's form) or 3 (ngspice's), got {count}"
                ));
            }
            ("limit", [nom, avar]) => {
                if draws.symmetric() >= 0.0 {
                    nom + avar
                } else {
                    nom - avar
                }
            }
            _ => unreachable!("`{lower}` with {count} arguments is handled by the caller"),
        };
        Ok(Some(value))
    }
}

/// Checks the arguments of `table(x, x1, y1, x2, y2, ...)`: pairs of numbers whose `x`
/// values do not decrease.
fn check_table(name: &str, arguments: &[Expr]) -> Result<(), String> {
    let count = arguments.len();
    if count < 3 || count.is_multiple_of(2) {
        return Err(format!(
            "`{name}` takes an x and pairs of points (x1, y1, x2, y2, ...), got {count} arguments"
        ));
    }
    let mut points = Vec::with_capacity(count - 1);
    for a in &arguments[1..] {
        match a {
            Expr::Number(v) => points.push(*v),
            _ => {
                return Err(format!(
                    "`{name}`: its points must not depend on the circuit"
                ));
            }
        }
    }
    for pair in points.chunks(2).collect::<Vec<_>>().windows(2) {
        let (before, after) = (pair[0][0], pair[1][0]);
        if after < before {
            return Err(format!(
                "`{name}`: the x values must not decrease ({after} comes after {before})"
            ));
        }
    }
    Ok(())
}

/// `c ? yes : no` with folded parts: decided now if `c` is a number. Otherwise `c` must
/// be a comparison, which gives exactly 0 or 1, so the formula's meaning never depends
/// on how a simulator reads other values.
fn choose(c: Expr, yes: Expr, no: Expr) -> Result<Expr, String> {
    match c {
        Expr::Number(condition) => Ok(if truth(condition)? { yes } else { no }),
        Expr::Compare(..) | Expr::Logic(..) | Expr::Not(_) => {
            Ok(Expr::Conditional(Box::new(c), Box::new(yes), Box::new(no)))
        }
        _ => Err(
            "a condition that depends on the circuit must be a comparison, such as `V(a) > 1`"
                .into(),
        ),
    }
}

/// Checks that an operand of `&`, `|` or `!` is a comparison or another boolean
/// operation, which are exactly 0 or 1. Simulators disagree on what other numbers mean as
/// true or false (LTspice's threshold is 0.5, PSpice's and ngspice's anything but 0).
fn boolean(operand: &Expr, symbol: &str) -> Result<(), String> {
    match operand {
        Expr::Compare(..) | Expr::Logic(..) | Expr::Not(_) => Ok(()),
        _ => Err(format!(
            "the boolean operator `{symbol}` needs a comparison on each side, such as `V(a) > 1 {symbol} V(b) < 2` (simulators disagree on what other numbers mean as true or false)"
        )),
    }
}

/// An operator applied to two numbers, with the errors a parameter value reports.
fn constant(op: BinaryOp, a: f64, b: f64) -> Result<f64, String> {
    match op {
        BinaryOp::Div if b == 0.0 => Err("division by zero".into()),
        BinaryOp::Pow if a < 0.0 && b.fract() != 0.0 => {
            Err(format!("{a} to the power {b} is not a real number"))
        }
        _ => Ok(op.apply(a, b)),
    }
}

/// Whether a condition holds. Simulators agree that 0 is false and that 1, which is
/// what comparisons give, is true. They do not agree on other values: most take
/// anything but 0 as true, and LTspice anything above 0.5.
fn truth(condition: f64) -> Result<bool, String> {
    if condition == 0.0 {
        Ok(false)
    } else if condition > 0.5 {
        Ok(true)
    } else {
        Err(format!(
            "the condition is {condition}, which is true in some simulators and false in others; write a comparison, such as `x > 0`"
        ))
    }
}
