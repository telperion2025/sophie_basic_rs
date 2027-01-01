// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use core::cell::RefCell;

#[cfg(not(feature = "std"))]
use alloc::{
    collections::BTreeMap,
    format,
    rc::Rc,
    string::{String, ToString},
};
#[cfg(feature = "std")]
use std::{collections::BTreeMap, rc::Rc};

use crate::error::{BasicError, Result};

/// Heap object shared by every alias of a BASIC object value. The
/// fields map lives in its own cell so a SUPER proxy (same fields,
/// parent class) can share storage with the receiver.
#[derive(Debug, Clone)]
pub struct ObjData {
    /// Uppercase class name (`""` for the NOTHING sentinel).
    pub class: String,
    pub fields: Rc<RefCell<BTreeMap<String, Value>>>,
}

#[derive(Debug, Clone)]
pub enum Value {
    Num(f64),
    Str(String),
    Obj(Rc<RefCell<ObjData>>),
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Obj(a), Value::Obj(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Value {
    pub fn num(n: f64) -> Self {
        Value::Num(n)
    }

    /// The class-name of an object value ("" for NOTHING), or None
    /// for numbers/strings.
    pub fn obj_class(&self) -> Option<String> {
        match self {
            Value::Obj(data) => Some(data.borrow().class.clone()),
            _ => None,
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Num(n) => *n != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Obj(_) => true,
        }
    }

    pub fn as_num(&self) -> Result<f64> {
        let n = match self {
            Value::Num(n) => *n,
            Value::Str(s) => s
                .trim()
                .parse::<f64>()
                .map_err(|_| BasicError::new("Type mismatch"))?,
            Value::Obj(_) => return Err(BasicError::new("Type mismatch")),
        };
        // Mirrors the original num() guard: non-finite values are
        // rejected wherever a number is consumed.
        if !n.is_finite() {
            return Err(BasicError::new("Number too big"));
        }
        Ok(n)
    }

    pub fn as_str(&self) -> String {
        match self {
            Value::Num(n) => format_number(*n),
            Value::Str(s) => s.clone(),
            // Objects have no string form; callers that need a type
            // error check for Obj explicitly (as_num does).
            Value::Obj(_) => String::new(),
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

/// Default `@%` value (width 10, precision 9, format G), as in the
/// original interpreter.
pub const DEFAULT_AT_PCT: u32 = 0x90A;

pub fn format_number(n: f64) -> String {
    format_number_at(n, DEFAULT_AT_PCT as i64)
}

/// BBC-style number formatting driven by `@%`: byte 0 = field width
/// (used by PRINT, not here), byte 1 = precision (0 means 9),
/// byte 2 = format (0 = G, 1 = E, 2 = F), byte 3 = STR$ flag.
/// Integers below 1e12 print plainly unless E/F format is selected;
/// everything else uses `%.Pg` (G, precision clamped to 1..=11),
/// `%.PE` (E) or `%.Pf` (F) with BBC exponent style (`E`, no `+`,
/// no leading zeros). Non-finite values yield the original's
/// unreachable-branch spellings; runtime numeric paths reject them
/// with "Number too big" before reaching here.
pub fn format_number_at(n: f64, at_pct: i64) -> String {
    if n.is_nan() {
        return "nan".to_string();
    }
    if n.is_infinite() {
        return if n.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }
    let pct = at_pct as u32;
    let fmt_byte = (pct >> 16) & 0xFF;
    if matches!(fmt_byte, 1 | 2) {
        return format_float_pct(n, pct);
    }
    if n.abs() < 1.0e12 && n == (n as i64) as f64 {
        return format!("{}", n as i64);
    }
    format_float_pct(n, pct)
}

fn format_float_pct(n: f64, pct: u32) -> String {
    let prec_byte = ((pct >> 8) & 0xFF) as usize;
    let prec = if prec_byte == 0 { 9 } else { prec_byte };
    match (pct >> 16) & 0xFF {
        1 => {
            let sci = format!("{:.*e}", prec.saturating_sub(1), n);
            bbc_exponent(&sci)
        }
        2 => format!("{:.*}", prec, n),
        _ => format_g(n, prec.clamp(1, 11)),
    }
}

fn bbc_exponent(sci: &str) -> String {
    match sci.split_once('e') {
        Some((mant, exp)) => {
            let exp: i32 = exp.parse().unwrap_or(0);
            if exp < 0 {
                format!("{mant}E-{}", exp.unsigned_abs())
            } else {
                format!("{mant}E{exp}")
            }
        }
        None => sci.to_string(),
    }
}

fn format_g(n: f64, prec: usize) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    let a = n.abs();
    let sci = format!("{:.*e}", prec - 1, a);
    let (mant, exp_text) = sci.split_once('e').unwrap();
    let exp: i32 = exp_text.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    if (-4..prec as i32).contains(&exp) {
        // Fixed notation: decimal point after exp+1 digits.
        if exp >= 0 {
            let int_len = (exp + 1) as usize;
            let int_part = &digits[..int_len.min(digits.len())];
            let frac = digits[int_len.min(digits.len())..].trim_end_matches('0');
            if frac.is_empty() {
                format!("{sign}{int_part}")
            } else {
                format!("{sign}{int_part}.{frac}")
            }
        } else {
            let zeros = (-exp - 1) as usize;
            let frac_full = format!("{}{}", "0".repeat(zeros), digits);
            let frac = frac_full.trim_end_matches('0');
            if frac.is_empty() {
                format!("{sign}0")
            } else {
                format!("{sign}0.{frac}")
            }
        }
    } else {
        let mut mant_text = String::new();
        mant_text.push(digits.chars().next().unwrap_or('0'));
        let rest = digits[1..].trim_end_matches('0');
        if !rest.is_empty() {
            mant_text.push('.');
            mant_text.push_str(rest);
        }
        if exp < 0 {
            format!("{sign}{mant_text}E-{}", exp.unsigned_abs())
        } else {
            format!("{sign}{mant_text}E{exp}")
        }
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
