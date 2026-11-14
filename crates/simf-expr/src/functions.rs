//! The built-in functions that are not random: their names, values and derivatives.

/// A built-in function of the expression language. Random functions are not here: they
/// are drawn once, when an expression is folded (see [`fold`](crate::fold)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// `abs(x)`
    Abs,
    /// `sqrt(x)`
    Sqrt,
    /// `exp(x)`
    Exp,
    /// `ln(x)`, also written `log(x)`: the natural logarithm.
    Ln,
    /// `log10(x)`
    Log10,
    /// `sin(x)`
    Sin,
    /// `cos(x)`
    Cos,
    /// `tan(x)`
    Tan,
    /// `asin(x)`
    Asin,
    /// `acos(x)`
    Acos,
    /// `atan(x)`
    Atan,
    /// `sinh(x)`
    Sinh,
    /// `cosh(x)`
    Cosh,
    /// `tanh(x)`
    Tanh,
    /// `floor(x)`
    Floor,
    /// `ceil(x)`
    Ceil,
    /// `int(x)`: rounds towards zero.
    Int,
    /// `round(x)`
    Round,
    /// `sgn(x)`: -1, 0 or 1.
    Sgn,
    /// `min(a, b)`
    Min,
    /// `max(a, b)`
    Max,
    /// `pow(x, y)`, the same as `x**y`.
    Pow,
    /// `pwr(x, y)`: `|x|**y`.
    Pwr,
    /// `atan2(y, x)`
    Atan2,
    /// `hypot(x, y)`
    Hypot,
    /// `limit(x, a, b)`: `x` clamped between `a` and `b`, in either order.
    Limit,
    /// `u(x)` (LTspice) or `stp(x)` (PSpice): 1 when `x > 0`, else 0. SPICE3's `u` is 0.5
    /// at 0.
    U,
    /// `uramp(x)`: `x` when `x > 0`, else 0.
    Uramp,
    /// `pwrs(x, y)`: `|x|**y` with the sign of `x`.
    Pwrs,
    /// `table(x, x1, y1, x2, y2, ...)`: the points' straight-line interpolation at `x`,
    /// held at the end values outside them. The points are numbers, with `x` values that
    /// do not decrease; two points at the same `x` make a step.
    Table,
}

/// The partial derivatives of `base**exponent`, whose value is `value`, with respect to
/// the base and the exponent. The second is 0 where the base is not positive, where
/// the logarithm it needs does not exist.
pub(crate) fn pow_partials(base: f64, exponent: f64, value: f64) -> (f64, f64) {
    let d_base = if exponent == 0.0 {
        0.0
    } else {
        exponent * base.powf(exponent - 1.0)
    };
    let d_exponent = if base > 0.0 { value * base.ln() } else { 0.0 };
    (d_base, d_exponent)
}

/// How many arguments a function takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arity {
    Exactly(usize),
    /// `x` and at least one pair of numbers.
    Table,
}

/// The value of `table(x, points...)` and its slope with respect to `x`.
fn table(x: f64, points: &[f64]) -> (f64, f64) {
    let n = points.len() / 2;
    let (px, py) = (|k: usize| points[2 * k], |k: usize| points[2 * k + 1]);
    if x.is_nan() {
        return (x, 0.0);
    }
    if x <= px(0) {
        return (py(0), 0.0);
    }
    for k in 0..n - 1 {
        if x < px(k + 1) {
            let (x0, y0, x1, y1) = (px(k), py(k), px(k + 1), py(k + 1));
            let slope = (y1 - y0) / (x1 - x0);
            return (y0 + slope * (x - x0), slope);
        }
    }
    (py(n - 1), 0.0)
}

impl Builtin {
    /// The function called `name` (lowercased), if there is one.
    pub(crate) fn find(name: &str) -> Option<Builtin> {
        use Builtin::*;
        Some(match name {
            "abs" => Abs,
            "sqrt" => Sqrt,
            "exp" => Exp,
            "ln" | "log" => Ln,
            "log10" => Log10,
            "sin" => Sin,
            "cos" => Cos,
            "tan" => Tan,
            "asin" => Asin,
            "acos" => Acos,
            "atan" => Atan,
            "sinh" => Sinh,
            "cosh" => Cosh,
            "tanh" => Tanh,
            "floor" => Floor,
            "ceil" => Ceil,
            "int" => Int,
            "round" => Round,
            "sgn" => Sgn,
            "min" => Min,
            "max" => Max,
            "pow" => Pow,
            "pwr" => Pwr,
            "atan2" => Atan2,
            "hypot" => Hypot,
            "limit" => Limit,
            "u" | "stp" => U,
            "uramp" => Uramp,
            "pwrs" => Pwrs,
            "table" => Table,
            _ => return None,
        })
    }

    pub(crate) fn arity(self) -> Arity {
        use Builtin::*;
        match self {
            Min | Max | Pow | Pwr | Pwrs | Atan2 | Hypot => Arity::Exactly(2),
            Limit => Arity::Exactly(3),
            Table => Arity::Table,
            _ => Arity::Exactly(1),
        }
    }

    /// The partial derivatives of the function at `x`, where its value is `value`, one
    /// per argument, into `out`. At a kink they are one-sided (see [`Tape`](crate::Tape)).
    pub(crate) fn partials(self, x: &[f64], value: f64, out: &mut [f64]) {
        use Builtin::*;
        match self {
            Abs => out[0] = if x[0] >= 0.0 { 1.0 } else { -1.0 },
            Sqrt => out[0] = 0.5 / value,
            Exp => out[0] = value,
            Ln => out[0] = 1.0 / x[0],
            Log10 => out[0] = 1.0 / (x[0] * std::f64::consts::LN_10),
            Sin => out[0] = x[0].cos(),
            Cos => out[0] = -x[0].sin(),
            Tan => out[0] = 1.0 + value * value,
            Asin => out[0] = 1.0 / (1.0 - x[0] * x[0]).sqrt(),
            Acos => out[0] = -1.0 / (1.0 - x[0] * x[0]).sqrt(),
            Atan => out[0] = 1.0 / (1.0 + x[0] * x[0]),
            Sinh => out[0] = x[0].cosh(),
            Cosh => out[0] = x[0].sinh(),
            Tanh => out[0] = 1.0 - value * value,
            Floor | Ceil | Int | Round | Sgn | U => out[0] = 0.0,
            Uramp => out[0] = f64::from(u8::from(x[0] > 0.0)),
            Pwrs => {
                let (base, exponent) = (x[0].abs(), x[1]);
                out[0] = if exponent == 0.0 {
                    0.0
                } else {
                    exponent * base.powf(exponent - 1.0)
                };
                out[1] = if base > 0.0 { value * base.ln() } else { 0.0 };
            }
            Table => {
                out.fill(0.0);
                out[0] = table(x[0], &x[1..]).1;
            }
            Min => {
                let first = x[0] <= x[1];
                out[0] = f64::from(u8::from(first));
                out[1] = f64::from(u8::from(!first));
            }
            Max => {
                let first = x[0] >= x[1];
                out[0] = f64::from(u8::from(first));
                out[1] = f64::from(u8::from(!first));
            }
            Pow => (out[0], out[1]) = pow_partials(x[0], x[1], value),
            Pwr => {
                let (base, exponent) = (x[0].abs(), x[1]);
                let sign = if x[0] >= 0.0 { 1.0 } else { -1.0 };
                out[0] = if exponent == 0.0 {
                    0.0
                } else {
                    sign * exponent * base.powf(exponent - 1.0)
                };
                out[1] = if base > 0.0 { value * base.ln() } else { 0.0 };
            }
            Atan2 => {
                let r2 = x[0] * x[0] + x[1] * x[1];
                (out[0], out[1]) = if r2 == 0.0 {
                    (0.0, 0.0)
                } else {
                    (x[1] / r2, -x[0] / r2)
                };
            }
            Hypot => {
                (out[0], out[1]) = if value == 0.0 {
                    (0.0, 0.0)
                } else {
                    (x[0] / value, x[1] / value)
                };
            }
            Limit => {
                out[..3].fill(0.0);
                let (low, high) = if x[1] <= x[2] { (1, 2) } else { (2, 1) };
                if x[0] < x[low] {
                    out[low] = 1.0;
                } else if x[0] > x[high] {
                    out[high] = 1.0;
                } else {
                    out[0] = 1.0;
                }
            }
        }
    }

    /// The function's value. Arguments outside its domain give NaN, as in `f64`.
    pub(crate) fn value(self, x: &[f64]) -> f64 {
        use Builtin::*;
        match self {
            Abs => x[0].abs(),
            Sqrt => x[0].sqrt(),
            Exp => x[0].exp(),
            Ln => x[0].ln(),
            Log10 => x[0].log10(),
            Sin => x[0].sin(),
            Cos => x[0].cos(),
            Tan => x[0].tan(),
            Asin => x[0].asin(),
            Acos => x[0].acos(),
            Atan => x[0].atan(),
            Sinh => x[0].sinh(),
            Cosh => x[0].cosh(),
            Tanh => x[0].tanh(),
            Floor => x[0].floor(),
            Ceil => x[0].ceil(),
            Int => x[0].trunc(),
            Round => x[0].round(),
            Sgn => {
                if x[0] > 0.0 {
                    1.0
                } else if x[0] < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            }
            Min => x[0].min(x[1]),
            Max => x[0].max(x[1]),
            Pow => x[0].powf(x[1]),
            Pwr => x[0].abs().powf(x[1]),
            Atan2 => x[0].atan2(x[1]),
            Hypot => x[0].hypot(x[1]),
            Limit => {
                let (low, high) = (x[1].min(x[2]), x[1].max(x[2]));
                if x[0] < low {
                    low
                } else if x[0] > high {
                    high
                } else {
                    x[0]
                }
            }
            U => f64::from(u8::from(x[0] > 0.0)),
            Uramp => {
                if x[0] > 0.0 {
                    x[0]
                } else {
                    0.0
                }
            }
            Pwrs => {
                if x[0] < 0.0 {
                    -(-x[0]).powf(x[1])
                } else {
                    x[0].powf(x[1])
                }
            }
            Table => table(x[0], &x[1..]).0,
        }
    }
}
