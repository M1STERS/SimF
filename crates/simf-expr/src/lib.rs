//! # simf-expr
//!
//! SimF's expression language. It gives the values of parameters (`{2*rload + 1k}`,
//! `.param tau = r*c`).
//!
//! An expression goes through two steps:
//!
//! 1. [`parse`] turns the text into an [`Expr`] tree, with names as written.
//! 2. [`fold`] resolves the names in a [`Names`] scope and computes what is constant: a
//!    parameter value comes out as a number. [`evaluate`] does both.
//!
//! ## The language
//!
//! `.param` is not part of Berkeley SPICE3; PSpice, ngspice and LTspice each have their
//! own expression language. SimF implements what they agree on:
//!
//! - numbers with SPICE suffixes (`4.7k`, `10u`), parameter names, `pi` and `e`;
//! - `+ - * /`, unary `-` and `+`, and parentheses or braces;
//! - `**` for powers. As in ngspice and LTspice, a sign binds tighter than `**`, so
//!   `-2**2` is 4: write `-(2**2)` for -4. It is right-associative: `2**3**2` is 2^9;
//! - comparisons `< <= > >= == !=`, which give 1 or 0, and `c ? a : b`;
//! - functions: `abs sqrt exp ln log log10 sin cos tan asin acos atan atan2 sinh cosh
//!   tanh min max pow pwr sgn floor ceil int round hypot if limit`. `log` is the natural
//!   logarithm, as in all three simulators.
//!
//! The random functions of Monte Carlo analysis come from two families, told apart by
//! their number of arguments. U is uniform in [-1, 1) and N is standard normal, both
//! drawn anew at each call from the run's [`Draws`]:
//!
//! | Function | Value | From |
//! | --- | --- | --- |
//! | `flat(x)` | `x·U` | LTspice |
//! | `gauss(x)` | `x·N` | LTspice |
//! | `mc(x, tol)` | `x·(1 + tol·U)` | LTspice |
//! | `aunif(nom, avar)` | `nom + avar·U` | ngspice, HSPICE |
//! | `unif(nom, rvar)` | `nom + nom·rvar·U` | ngspice, HSPICE |
//! | `limit(nom, avar)` | `nom + avar` if U ≥ 0, else `nom - avar` | ngspice |
//! | `agauss(nom, avar, sig)` | `nom + avar/sig·N` | ngspice, HSPICE |
//! | `gauss(nom, rvar, sig)` | `nom + nom·rvar/sig·N` | ngspice, HSPICE |
//!
//! `limit(x, lo, hi)`, with three arguments, is not random: it clamps `x`. `?:` and
//! `if` fold both of their branches, so a random function in the branch not taken
//! still uses its numbers.
//!
//! Where they disagree, the expression is rejected instead of guessed:
//! - `^` is a power in ngspice and PSpice but a boolean XOR in LTspice, and `&`, `|`,
//!   `!` convert to booleans differently.
//! - A condition (of `?:` or `if`) is false when it is 0 and true when it is above 0.5,
//!   which covers what comparisons give. Other values are true for some simulators and
//!   false for others (LTspice's threshold is 0.5), so they are an error.
//! - A negative number to a non-integer power is an error (LTspice gives 0).

mod expr;
mod fold;
mod functions;
mod lex;
mod parse;
mod random;
mod tape;
mod value;

pub use expr::{BinaryOp, Comparison, Expr, Input, LogicOp};
pub use fold::{Function, Kind, Names, evaluate, fold, formula, is_function};
pub use functions::Builtin;
pub use parse::parse;
pub use random::{DEFAULT_SEED, Draws};
pub use tape::{Tape, Workspace};
pub use value::parse_value;
