// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
#[cfg(not(feature = "std"))]
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::error::{BasicError, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Str(String),
    Ident(String),
    Sym(char),
    Op(String),
}

impl Token {
    pub fn ident(&self) -> Option<&str> {
        match self {
            Token::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn is_ident(&self, expected: &str) -> bool {
        matches!(self, Token::Ident(s) if s.eq_ignore_ascii_case(expected))
    }

    pub fn is_sym(&self, expected: char) -> bool {
        matches!(self, Token::Sym(c) if *c == expected)
    }
}

pub fn lex_line(source: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }

        if ch == '"' {
            i += 1;
            let mut value = String::new();
            let mut closed = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '"' {
                    if i + 1 < chars.len() && chars[i + 1] == '"' {
                        value.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                value.push(c);
                i += 1;
            }
            if !closed {
                return Err(BasicError::new("Unterminated string"));
            }
            out.push(Token::Str(value));
            continue;
        }

        if ch.is_ascii_digit()
            || (ch == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let start = i;
            if ch == '&' {
                // handled below
            }
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let exp = i;
                i += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                let digits = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if digits == i {
                    i = exp;
                }
            }
            let text: String = chars[start..i].iter().collect();
            let value = text
                .parse::<f64>()
                .map_err(|_| BasicError::new(format!("Bad number {:?}", text)))?;
            out.push(Token::Number(value));
            continue;
        }

        if ch == '&' {
            i += 1;
            if i < chars.len() && (chars[i] == 'H' || chars[i] == 'h') {
                i += 1;
            }
            let start = i;
            while i < chars.len() && chars[i].is_ascii_hexdigit() {
                i += 1;
            }
            if start == i {
                return Err(BasicError::new("Bad hexadecimal number"));
            }
            let text: String = chars[start..i].iter().collect();
            let value = u64::from_str_radix(&text, 16)
                .map_err(|_| BasicError::new("Bad hexadecimal number"))?;
            out.push(Token::Number(value as f64));
            continue;
        }

        if is_ident_start(ch) {
            let start = i;
            i += 1;
            while i < chars.len() && is_ident_body(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if word.eq_ignore_ascii_case("REM") {
                break;
            }
            out.push(Token::Ident(word));
            continue;
        }

        if (ch == '<' || ch == '>') && i + 1 < chars.len() && chars[i + 1] == '=' {
            out.push(Token::Op(format!("{}{}", ch, '=')));
            i += 2;
            continue;
        }
        if ch == '<' && i + 1 < chars.len() && chars[i + 1] == '>' {
            out.push(Token::Op("<>".to_string()));
            i += 2;
            continue;
        }
        if matches!(
            ch,
            '+' | '-'
                | '*'
                | '/'
                | '^'
                | '='
                | '<'
                | '>'
                | '('
                | ')'
                | ','
                | ';'
                | ':'
                | '.'
                | '#'
                | '?'
                | '!'
                | '~'
                | '$'
        ) {
            out.push(Token::Sym(ch));
            i += 1;
            continue;
        }

        return Err(BasicError::new(format!(
            "Mistake: unexpected character {:?}",
            ch
        )));
    }

    Ok(out)
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '@'
}

fn is_ident_body(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | '%' | '@')
}
