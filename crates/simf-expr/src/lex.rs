//! Splits the text of an expression into tokens.

use crate::value::parse_value;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    Number(f64),
    Name(String),
    /// `V(...)` or `I(...)`: the letter as written and the names between the
    /// parentheses. They are read as raw text, because node names may contain characters
    /// other names cannot, as in `V(x1:out)` or `V(N001, in-)`.
    Probe(char, Vec<String>),
    /// An operator or punctuation: `+ - * / ** ( ) , ? : < <= > >= == != & | !`.
    Symbol(&'static str),
}

impl Token {
    pub(crate) fn text(&self) -> String {
        match self {
            Token::Number(v) => v.to_string(),
            Token::Name(n) => n.clone(),
            Token::Probe(letter, names) => format!("{letter}({})", names.join(", ")),
            Token::Symbol(s) => (*s).to_string(),
        }
    }
}

pub(crate) fn lex(text: &str) -> Result<Vec<Token>, String> {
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
            let value =
                parse_value(&literal).ok_or_else(|| format!("`{literal}` is not a number"))?;
            tokens.push(Token::Number(value));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.' | '$'))
            {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            let mut open = i;
            while open < chars.len() && chars[open].is_whitespace() {
                open += 1;
            }
            let probe = matches!(name.as_str(), "v" | "V" | "i" | "I");
            if probe && chars.get(open) == Some(&'(') {
                let letter = name.chars().next().unwrap_or('V');
                let Some(close) = chars[open..].iter().position(|&c| c == ')') else {
                    return Err(format!("`{letter}(` has no closing `)`"));
                };
                let inside: String = chars[open + 1..open + close].iter().collect();
                let names: Vec<String> = inside.split(',').map(|n| n.trim().to_string()).collect();
                if names.iter().any(String::is_empty) {
                    return Err(format!("`{letter}({inside})` has an empty name"));
                }
                tokens.push(Token::Probe(letter, names));
                i = open + close + 1;
            } else {
                tokens.push(Token::Name(name));
            }
        } else {
            let (symbol, length) = match (c, next) {
                ('*', Some('*')) => ("**", 2),
                ('<', Some('=')) => ("<=", 2),
                ('>', Some('=')) => (">=", 2),
                ('=', Some('=')) => ("==", 2),
                ('!', Some('=')) => ("!=", 2),
                ('&', Some('&')) => ("&", 2),
                ('|', Some('|')) => ("|", 2),
                ('&', _) => ("&", 1),
                ('|', _) => ("|", 1),
                ('!', _) => ("!", 1),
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
                _ => return Err(format!("unexpected character `{c}`")),
            };
            tokens.push(Token::Symbol(symbol));
            i += length;
        }
    }
    Ok(tokens)
}
