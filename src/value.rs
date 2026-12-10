#[cfg(not(feature = "std"))]
use alloc::{
    format,
    string::{String, ToString},
};

use crate::error::{BasicError, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(f64),
    Str(String),
}

impl Value {
    pub fn num(n: f64) -> Self {
        Value::Num(n)
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Num(n) => *n != 0.0,
            Value::Str(s) => !s.is_empty(),
        }
    }

    pub fn as_num(&self) -> Result<f64> {
        match self {
            Value::Num(n) => Ok(*n),
            Value::Str(s) => s
                .trim()
                .parse::<f64>()
                .map_err(|_| BasicError::new("Type mismatch")),
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Value::Num(n) => format_number(*n),
            Value::Str(s) => s.clone(),
        }
    }

    pub fn as_int(&self) -> Result<i64> {
        Ok(self.as_num()? as i64)
    }

    pub fn default_for_name(name: &str) -> Self {
        if name.ends_with('$') {
            Value::Str(String::new())
        } else {
            Value::Num(0.0)
        }
    }
}

pub fn format_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n.is_infinite() {
        return if n.is_sign_negative() {
            "-Inf".to_string()
        } else {
            "Inf".to_string()
        };
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.abs() < 1.0e15 && n == (n as i64) as f64 {
        return format!("{}", n as i64);
    }
    let text = format!("{}", n);
    if text.contains('e') || text.contains('E') {
        text
    } else {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub fn compare(left: &Value, right: &Value) -> Result<core::cmp::Ordering> {
    match (left, right) {
        (Value::Str(a), Value::Str(b)) => Ok(a.cmp(b)),
        _ => {
            let a = left.as_num()?;
            let b = right.as_num()?;
            a.partial_cmp(&b)
                .ok_or_else(|| BasicError::new("Type mismatch"))
        }
    }
}
