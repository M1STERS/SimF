//! Parameter expressions: `{2*rload + 1k}`, `.param tau = r*c`.
//!
//! `.param` is not part of Berkeley SPICE3; PSpice, ngspice and LTspice each have their
//! own expression language. This module implements what they agree on:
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
//! Where they disagree, the expression is rejected instead of guessed:
//! - `^` is a power in ngspice and PSpice but a boolean XOR in LTspice, and `&`, `|`,
//!   `!` convert to booleans differently.
//! - A condition (of `?:` or `if`) is false when it is 0 and true when it is above 0.5,
//!   which covers what comparisons give. Other values are true for some simulators and
//!   false for others (LTspice's threshold is 0.5), so they are an error.
//! - A negative number to a non-integer power is an error (LTspice gives 0).

/// Looks a parameter up by name: `Ok(None)` if it is not defined, `Err` if its own
/// definition cannot be evaluated.
pub(crate) type Lookup<'a> = dyn FnMut(&str) -> Result<Option<f64>, String> + 'a;

/// Evaluates `text`. Parameter names are resolved with `lookup`.
pub(crate) fn evaluate(text: &str, lookup: &mut Lookup<'_>) -> Result<f64, String> {
    let tokens = lex(text)?;
    let mut parser = Parser {
        tokens: &tokens,
        position: 0,
        lookup,
    };
    let value = parser.ternary()?;
    if let Some(extra) = parser.peek() {
        return Err(format!("unexpected `{}`", extra.text()));
    }
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("the result is not a finite number ({value})"))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Name(String),
    /// An operator or punctuation: `+ - * / ** ( ) , ? : < <= > >= == !=`.
    Symbol(&'static str),
}

impl Token {
    fn text(&self) -> String {
        match self {
            Token::Number(v) => v.to_string(),
            Token::Name(n) => n.clone(),
            Token::Symbol(s) => (*s).to_string(),
        }
    }
}

fn lex(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && next.is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // An exponent: `e` or `E`, an optional sign, and at least one digit.
            if i < chars.len() && matches!(chars[i], 'e' | 'E') {
                let mut k = i + 1;
                if k < chars.len() && matches!(chars[k], '+' | '-') {
                    k += 1;
                }
                if k < chars.len() && chars[k].is_ascii_digit() {
                    while k < chars.len() && chars[k].is_ascii_digit() {
                        k += 1;
                    }
                    i = k;
                }
            }
            // A scale suffix and unit letters: `k`, `Meg`, `uF`.
            while i < chars.len() && (chars[i].is_alphabetic() || chars[i] == 'µ') {
                i += 1;
            }
            let literal: String = chars[start..i].iter().collect();
            let value = crate::value::parse_value(&literal)
                .ok_or_else(|| format!("`{literal}` is not a number"))?;
            tokens.push(Token::Number(value));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.' | '$'))
            {
                i += 1;
            }
            tokens.push(Token::Name(chars[start..i].iter().collect()));
        } else {
            let (symbol, length) = match (c, next) {
                ('*', Some('*')) => ("**", 2),
                ('<', Some('=')) => ("<=", 2),
                ('>', Some('=')) => (">=", 2),
                ('=', Some('=')) => ("==", 2),
                ('!', Some('=')) => ("!=", 2),
                ('+', _) => ("+", 1),
                ('-', _) => ("-", 1),
                ('*', _) => ("*", 1),
                ('/', _) => ("/", 1),
                ('(' | '{', _) => ("(", 1),
                (')' | '}', _) => (")", 1),
                (',', _) => (",", 1),
                ('?', _) => ("?", 1),
                (':', _) => (":", 1),
                ('<', _) => ("<", 1),
                ('>', _) => (">", 1),
                ('^', _) => {
                    return Err(
                        "`^` is a power in some simulators and a boolean XOR in LTspice; write `**` for a power"
                            .into(),
                    );
                }
                ('&' | '|' | '!', _) => {
                    return Err(format!(
                        "the boolean operator `{c}` is not supported (simulators disagree on its meaning); use comparisons and `if(c, a, b)`"
                    ));
                }
                _ => return Err(format!("unexpected character `{c}`")),
            };
            tokens.push(Token::Symbol(symbol));
            i += length;
        }
    }
    Ok(tokens)
}

struct Parser<'a, 'b> {
    tokens: &'a [Token],
    position: usize,
    lookup: &'a mut Lookup<'b>,
}

impl Parser<'_, '_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    /// Consumes the next token if it is the symbol `symbol`.
    fn accept(&mut self, symbol: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Symbol(s)) if *s == symbol);
        if found {
            self.position += 1;
        }
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<(), String> {
        if self.accept(symbol) {
            Ok(())
        } else {
            Err(match self.peek() {
                Some(token) => format!("expected `{symbol}`, found `{}`", token.text()),
                None => format!("expected `{symbol}` at the end"),
            })
        }
    }

    /// `comparison ? ternary : ternary`. A condition is true when it is not zero.
    fn ternary(&mut self) -> Result<f64, String> {
        let condition = self.comparison()?;
        if !self.accept("?") {
            return Ok(condition);
        }
        let yes = self.ternary()?;
        self.expect(":")?;
        let no = self.ternary()?;
        Ok(if truth(condition)? { yes } else { no })
    }

    fn comparison(&mut self) -> Result<f64, String> {
        let left = self.sum()?;
        let compare: fn(&f64, &f64) -> bool = if self.accept("<=") {
            f64::le
        } else if self.accept(">=") {
            f64::ge
        } else if self.accept("==") {
            f64::eq
        } else if self.accept("!=") {
            f64::ne
        } else if self.accept("<") {
            f64::lt
        } else if self.accept(">") {
            f64::gt
        } else {
            return Ok(left);
        };
        let right = self.sum()?;
        Ok(f64::from(u8::from(compare(&left, &right))))
    }

    fn sum(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        loop {
            if self.accept("+") {
                value += self.product()?;
            } else if self.accept("-") {
                value -= self.product()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.power()?;
        loop {
            if self.accept("*") {
                value *= self.power()?;
            } else if self.accept("/") {
                let divisor = self.power()?;
                if divisor == 0.0 {
                    return Err("division by zero".into());
                }
                value /= divisor;
            } else {
                return Ok(value);
            }
        }
    }

    /// `unary ** power`, right-associative: `2**3**2` is 2^9, and `2**-1` is 0.5. The
    /// sign of the base belongs to it: `-2**2` is 4.
    fn power(&mut self) -> Result<f64, String> {
        let base = self.unary()?;
        if !self.accept("**") {
            return Ok(base);
        }
        let exponent = self.power()?;
        if base < 0.0 && exponent.fract() != 0.0 {
            return Err(format!(
                "{base} to the power {exponent} is not a real number"
            ));
        }
        Ok(base.powf(exponent))
    }

    fn unary(&mut self) -> Result<f64, String> {
        if self.accept("-") {
            Ok(-self.unary()?)
        } else if self.accept("+") {
            self.unary()
        } else {
            self.primary()
        }
    }

    fn primary(&mut self) -> Result<f64, String> {
        let Some(token) = self.peek().cloned() else {
            return Err("the expression ends too soon".into());
        };
        self.position += 1;
        match token {
            Token::Number(value) => Ok(value),
            Token::Symbol("(") => {
                let value = self.ternary()?;
                self.expect(")")?;
                Ok(value)
            }
            Token::Symbol(other) => Err(format!("unexpected `{other}`")),
            Token::Name(name) => {
                if self.accept("(") {
                    if name.eq_ignore_ascii_case("v") || name.eq_ignore_ascii_case("i") {
                        return Err(format!(
                            "`{name}(...)` is a voltage or current of the circuit; expressions of circuit quantities (behavioral sources) arrive in Phase 5 and are not supported yet"
                        ));
                    }
                    let mut arguments = Vec::new();
                    if !self.accept(")") {
                        loop {
                            arguments.push(self.ternary()?);
                            if self.accept(")") {
                                break;
                            }
                            self.expect(",")?;
                        }
                    }
                    call(&name, &arguments)
                } else if let Some(value) = (self.lookup)(&name)? {
                    Ok(value)
                } else {
                    match name.to_ascii_lowercase().as_str() {
                        "pi" => Ok(std::f64::consts::PI),
                        "e" => Ok(std::f64::consts::E),
                        _ => Err(format!("the parameter `{name}` is not defined")),
                    }
                }
            }
        }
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

fn call(name: &str, arguments: &[f64]) -> Result<f64, String> {
    let lower = name.to_ascii_lowercase();
    let one: Option<fn(f64) -> f64> = match lower.as_str() {
        "abs" => Some(f64::abs),
        "sqrt" => Some(f64::sqrt),
        "exp" => Some(f64::exp),
        "ln" | "log" => Some(f64::ln),
        "log10" => Some(f64::log10),
        "sin" => Some(f64::sin),
        "cos" => Some(f64::cos),
        "tan" => Some(f64::tan),
        "asin" => Some(f64::asin),
        "acos" => Some(f64::acos),
        "atan" => Some(f64::atan),
        "sinh" => Some(f64::sinh),
        "cosh" => Some(f64::cosh),
        "tanh" => Some(f64::tanh),
        "floor" => Some(f64::floor),
        "ceil" => Some(f64::ceil),
        "int" => Some(f64::trunc),
        "round" => Some(f64::round),
        "sgn" => Some(|x| {
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }),
        _ => None,
    };
    let two: Option<fn(f64, f64) -> f64> = match lower.as_str() {
        "min" => Some(f64::min),
        "max" => Some(f64::max),
        "pow" => Some(f64::powf),
        "pwr" => Some(|x, y| x.abs().powf(y)),
        "atan2" => Some(f64::atan2),
        "hypot" => Some(f64::hypot),
        _ => None,
    };
    let wrong_count = |expected: usize| {
        Err(format!(
            "`{name}` takes {expected} argument{}, got {}",
            if expected == 1 { "" } else { "s" },
            arguments.len()
        ))
    };
    if let Some(f) = one {
        return match arguments {
            [x] => Ok(f(*x)),
            _ => wrong_count(1),
        };
    }
    if let Some(f) = two {
        return match arguments {
            [x, y] => Ok(f(*x, *y)),
            _ => wrong_count(2),
        };
    }
    match (lower.as_str(), arguments) {
        ("if", [condition, yes, no]) => Ok(if truth(*condition)? { *yes } else { *no }),
        ("limit", [x, a, b]) => Ok(x.clamp(a.min(*b), a.max(*b))),
        ("if" | "limit", _) => wrong_count(3),
        _ => Err(format!("`{name}` is not a known function")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> Result<f64, String> {
        evaluate(text, &mut |name| {
            Ok(match name.to_ascii_lowercase().as_str() {
                "r" => Some(1e3),
                "c" => Some(1e-6),
                "e" => Some(42.0),
                _ => None,
            })
        })
    }

    fn close(text: &str, expected: f64) {
        let value = eval(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert!(
            (value - expected).abs() <= 1e-12 * expected.abs().max(1.0),
            "{text} = {value}, expected {expected}"
        );
    }

    #[test]
    fn arithmetic_and_precedence() {
        close("1 + 2 * 3", 7.0);
        close("(1 + 2) * 3", 9.0);
        close("{1 + 2} * 3", 9.0);
        close("10 - 4 - 3", 3.0);
        close("2 / 4 / 2", 0.25);
        // A sign binds tighter than `**`, as in ngspice and LTspice.
        close("-2**2", 4.0);
        close("-(2**2)", -4.0);
        close("1 - 2**2", -3.0);
        close("2**3**2", 512.0);
        close("2**-1", 0.5);
        close("2**-2**2", 16.0);
        close("(-2)**3", -8.0);
        close("2 * 3**2", 18.0);
        close("- -3", 3.0);
        close("1.5e3 + 2E-3", 1500.002);
    }

    #[test]
    fn spice_numbers_and_parameters() {
        close("4.7k", 4700.0);
        close("2*1Meg + 10u", 2e6 + 10e-6);
        close("R*C", 1e-3);
        close("1/(2*pi*r*c)", 1.0 / (2.0 * std::f64::consts::PI * 1e-3));
        close(".5k", 500.0);
        // A parameter named `e` wins over the constant.
        close("e", 42.0);
        assert!(
            eval("missing + 1")
                .unwrap_err()
                .contains("`missing` is not defined")
        );
    }

    #[test]
    fn functions_comparisons_and_conditions() {
        close("sqrt(16) + abs(-2)", 6.0);
        close("log(exp(2))", 2.0);
        close("log10(1000)", 3.0);
        close("max(3, min(10, 7))", 7.0);
        close("pow(2, 10)", 1024.0);
        close("pwr(-2, 2)", 4.0);
        close("atan2(1, 1)", std::f64::consts::FRAC_PI_4);
        close(
            "int(2.7) + floor(-2.5) + ceil(2.1) + sgn(-5)",
            2.0 - 3.0 + 3.0 - 1.0,
        );
        close("3 > 2", 1.0);
        close("3 <= 2", 0.0);
        close("r == 1k ? 5 : 6", 5.0);
        close("if(r != 1k, 5, 6)", 6.0);
        // 0 is false; what is clearly true (above 0.5) is true.
        close("0 ? 5 : 6", 6.0);
        close("if(2, 5, 6)", 5.0);
        close("limit(12, 0, 5) + limit(-3, 5, 0)", 5.0);
    }

    #[test]
    fn errors_say_what_is_wrong() {
        for (text, needle) in [
            ("2 ^ 3", "write `**`"),
            ("1 & 0", "boolean operator `&`"),
            ("1 / 0", "division by zero"),
            ("sqrt(-1)", "not a finite number"),
            ("(-2)**0.5", "-2 to the power 0.5 is not a real number"),
            ("0.3 ? 1 : 2", "the condition is 0.3"),
            ("if(-1, 1, 2)", "the condition is -1"),
            ("2 +", "ends too soon"),
            ("(2 + 3", "expected `)`"),
            ("2 3", "unexpected `3`"),
            ("frob(1)", "`frob` is not a known function"),
            ("V(out) * 2", "behavioral sources"),
            ("min(1)", "`min` takes 2 arguments, got 1"),
            ("1 # 2", "unexpected character `#`"),
            ("1.2.3", "`1.2.3` is not a number"),
        ] {
            let error = eval(text).unwrap_err();
            assert!(
                error.contains(needle),
                "{text}: `{error}` should mention `{needle}`"
            );
        }
    }
}
