//! Text to [`Expr`]: a recursive-descent parser.

use crate::expr::{BinaryOp, Comparison, Expr, LogicOp};
use crate::lex::{Token, lex};

/// How many parentheses, conditions or signs may be open at once.
const MAX_NESTING: usize = 200;

/// How many operators in a row, `a + b + c...`, a formula may have in all: each makes the
/// tree one level higher.
const MAX_OPERATORS: usize = 1000;

/// Parses `text` into a tree. Names are kept as written; [`fold`](crate::fold)
/// resolves them.
pub fn parse(text: &str) -> Result<Expr, String> {
    let tokens = lex(text)?;
    let mut parser = Parser {
        tokens: &tokens,
        position: 0,
        nesting: 0,
        operators: 0,
    };
    let expr = parser.ternary()?;
    if let Some(extra) = parser.peek() {
        return Err(format!("unexpected `{}`", extra.text()));
    }
    Ok(expr)
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
    nesting: usize,
    operators: usize,
}

impl Parser<'_> {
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

    /// What `inner` parses, one level deeper.
    fn nested(
        &mut self,
        inner: impl FnOnce(&mut Self) -> Result<Expr, String>,
    ) -> Result<Expr, String> {
        if self.nesting >= MAX_NESTING {
            return Err(format!(
                "the formula is nested more than {MAX_NESTING} levels deep"
            ));
        }
        self.nesting += 1;
        let value = inner(self);
        self.nesting -= 1;
        value
    }

    /// Counts an operator.
    fn chained(&mut self) -> Result<(), String> {
        self.operators += 1;
        if self.operators > MAX_OPERATORS {
            return Err(format!(
                "the formula has more than {MAX_OPERATORS} operators"
            ));
        }
        Ok(())
    }

    /// `or ? ternary : ternary`.
    fn ternary(&mut self) -> Result<Expr, String> {
        self.nested(Self::condition)
    }

    fn condition(&mut self) -> Result<Expr, String> {
        let condition = self.or()?;
        if !self.accept("?") {
            return Ok(condition);
        }
        let yes = self.ternary()?;
        self.expect(":")?;
        let no = self.ternary()?;
        Ok(Expr::Conditional(
            Box::new(condition),
            Box::new(yes),
            Box::new(no),
        ))
    }

    /// `and | and ...`
    fn or(&mut self) -> Result<Expr, String> {
        let mut value = self.and()?;
        while self.accept("|") {
            self.chained()?;
            value = Expr::Logic(LogicOp::Or, Box::new(value), Box::new(self.and()?));
        }
        Ok(value)
    }

    /// `comparison & comparison ...`: `&` binds tighter than `|`.
    fn and(&mut self) -> Result<Expr, String> {
        let mut value = self.comparison()?;
        while self.accept("&") {
            self.chained()?;
            value = Expr::Logic(LogicOp::And, Box::new(value), Box::new(self.comparison()?));
        }
        Ok(value)
    }

    fn comparison(&mut self) -> Result<Expr, String> {
        let left = self.sum()?;
        let op = if self.accept("<=") {
            Comparison::Le
        } else if self.accept(">=") {
            Comparison::Ge
        } else if self.accept("==") {
            Comparison::Eq
        } else if self.accept("!=") {
            Comparison::Ne
        } else if self.accept("<") {
            Comparison::Lt
        } else if self.accept(">") {
            Comparison::Gt
        } else {
            return Ok(left);
        };
        let right = self.sum()?;
        Ok(Expr::Compare(op, Box::new(left), Box::new(right)))
    }

    fn sum(&mut self) -> Result<Expr, String> {
        let mut value = self.product()?;
        loop {
            let op = if self.accept("+") {
                BinaryOp::Add
            } else if self.accept("-") {
                BinaryOp::Sub
            } else {
                return Ok(value);
            };
            self.chained()?;
            value = Expr::Binary(op, Box::new(value), Box::new(self.product()?));
        }
    }

    fn product(&mut self) -> Result<Expr, String> {
        let mut value = self.power()?;
        loop {
            let op = if self.accept("*") {
                BinaryOp::Mul
            } else if self.accept("/") {
                BinaryOp::Div
            } else {
                return Ok(value);
            };
            self.chained()?;
            value = Expr::Binary(op, Box::new(value), Box::new(self.power()?));
        }
    }

    /// `unary ** power`, right-associative: `2**3**2` is 2^9, and `2**-1` is 0.5. The
    /// sign of the base belongs to it: `-2**2` is 4.
    fn power(&mut self) -> Result<Expr, String> {
        let base = self.unary()?;
        if !self.accept("**") {
            return Ok(base);
        }
        let exponent = self.nested(Self::power)?;
        Ok(Expr::Binary(
            BinaryOp::Pow,
            Box::new(base),
            Box::new(exponent),
        ))
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.accept("!") {
            Ok(Expr::Not(Box::new(self.nested(Self::unary)?)))
        } else if self.accept("-") {
            Ok(Expr::Neg(Box::new(self.nested(Self::unary)?)))
        } else if self.accept("+") {
            self.nested(Self::unary)
        } else {
            self.primary()
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(token) = self.peek().cloned() else {
            return Err("the expression ends too soon".into());
        };
        self.position += 1;
        match token {
            Token::Number(value) => Ok(Expr::Number(value)),
            Token::Symbol("(") => {
                let value = self.ternary()?;
                self.expect(")")?;
                Ok(value)
            }
            Token::Symbol(other) => Err(format!("unexpected `{other}`")),
            Token::Probe(letter, mut names) => {
                if letter.eq_ignore_ascii_case(&'v') {
                    match names.len() {
                        1 => Ok(Expr::Voltage(names.remove(0), None)),
                        2 => {
                            let b = names.pop();
                            Ok(Expr::Voltage(names.remove(0), b))
                        }
                        n => Err(format!("`{letter}(...)` takes one node or two, got {n}")),
                    }
                } else if names.len() == 1 {
                    Ok(Expr::Current(names.remove(0)))
                } else {
                    Err(format!(
                        "`{letter}(...)` takes one device name, got {}",
                        names.len()
                    ))
                }
            }
            Token::Name(name) => {
                if !self.accept("(") {
                    return Ok(Expr::Name(name));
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
                Ok(Expr::Call(name, arguments))
            }
        }
    }
}
