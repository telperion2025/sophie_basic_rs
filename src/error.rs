// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use core::fmt;

#[cfg(not(feature = "std"))]
use alloc::string::String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicError {
    pub message: String,
    pub line: Option<u32>,
    pub code: Option<i64>,
    /// When true, span error handling must not attach a line (the
    /// original's class-scan/interface errors report no line).
    pub line_suppressed: bool,
}

impl BasicError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: None,
            code: None,
            line_suppressed: false,
        }
    }

    pub fn without_line(mut self) -> Self {
        self.line = None;
        self.line_suppressed = true;
        self
    }

    pub fn with_code(mut self, code: i64) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_line(mut self, line: u32) -> Self {
        if self.line.is_none() && !self.line_suppressed {
            self.line = Some(line);
        }
        self
    }

    pub fn at(message: impl Into<String>, line: u32) -> Self {
        Self {
            message: message.into(),
            line: Some(line),
            code: None,
            line_suppressed: false,
        }
    }
}

/// BBC-style core error numbers by message (mirrors the original
/// interpreter's table): exact match first, else longest prefix.
/// Messages not listed keep ERR = 0; explicit `ERROR n,msg` wins.
pub fn error_code_for(message: &str) -> i64 {
    const CODES: &[(&str, i64)] = &[
        ("Mistake", 4),
        ("Missing ,", 5),
        ("Type mismatch", 6),
        ("Not in a function", 7),
        ("No FN", 7),
        ("Missing \"", 9),
        ("Bad DIM", 10),
        ("DIM space", 11),
        ("No room", 11),
        ("Not LOCAL", 12),
        ("LOCAL outside PROC/FN", 12),
        ("No PROC", 13),
        ("Not in a procedure", 13),
        ("Not in a PROC/FN", 13),
        ("Array", 14),
        ("Bad subscript", 15),
        ("Syntax error", 16),
        ("Escape", 17),
        ("Division by zero", 18),
        ("String too long", 19),
        ("Number too big", 20),
        ("Bad number", 20),
        ("-ve root", 21),
        ("Negative root", 21),
        ("Log range", 22),
        ("Logarithm range", 22),
        ("Accuracy lost", 23),
        ("Exp range", 24),
        ("Exponent range", 24),
        ("No such variable", 26),
        ("No such field", 26),
        ("No such class", 26),
        ("No such method", 29),
        ("Missing )", 27),
        ("Bad HEX", 28),
        ("No such FN/PROC", 29),
        ("Bad call", 30),
        ("Arguments", 31),
        ("No FOR", 32),
        ("Not in a FOR loop", 32),
        ("Can't match FOR", 33),
        ("FOR variable", 34),
        ("No TO", 36),
        ("No GOSUB", 38),
        ("Not in a subroutine", 38),
        ("ON syntax", 39),
        ("ON range", 40),
        ("No such line", 41),
        ("No more DATA", 42),
        ("Out of DATA", 42),
        ("No REPEAT", 43),
        ("Not in a REPEAT loop", 43),
        ("Missing #", 45),
        ("Bad channel", 222),
        ("Channel", 222),
        ("Too many open files", 192),
        ("Access denied", 189),
        ("No such file", 214),
        ("File not found", 214),
        ("Cannot open file", 214),
        ("Bad string", 253),
        ("Bad command", 254),
    ];
    let base = message.split(" at line ").next().unwrap_or(message).trim();
    for (text, code) in CODES {
        if base == *text {
            return *code;
        }
    }
    let mut best: Option<i64> = None;
    let mut best_len = 0usize;
    for (text, code) in CODES {
        if base.starts_with(text) && text.len() > best_len {
            best_len = text.len();
            best = Some(*code);
        }
    }
    best.unwrap_or(0)
}

impl fmt::Display for BasicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{} at line {}", self.message, line),
            None => write!(f, "{}", self.message),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for BasicError {}

pub type Result<T> = core::result::Result<T, BasicError>;
