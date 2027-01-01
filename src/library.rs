// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::error::{BasicError, Result};

pub fn expand_library_source(
    source: &str,
    base: &Path,
    stack: &mut Vec<PathBuf>,
) -> Result<String> {
    let mut out = String::new();
    for line in source.lines() {
        let (_, body) = split_line_number(line);
        let trimmed = body.trim();
        if let Some(rest) = strip_keyword(trimmed, "LIBRARY") {
            let raw = rest.trim();
            let name = unquote(raw);
            if name.is_empty() {
                return Err(BasicError::new("Mistake"));
            }
            let path = if Path::new(&name).is_absolute() {
                PathBuf::from(&name)
            } else {
                base.join(&name)
            };
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if stack.contains(&canonical) {
                return Err(BasicError::new(format!("LIBRARY cycle: {:?}", path)));
            }
            let text = std::fs::read_to_string(&path).map_err(|error| {
                BasicError::new(format!("Cannot load library {:?}: {}", path, error))
            })?;
            stack.push(canonical);
            let parent = path.parent().unwrap_or_else(|| Path::new("."));
            let expanded = expand_library_source(&text, parent, stack)?;
            stack.pop();
            out.push_str(&expanded);
            if !expanded.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    Ok(out)
}

fn split_line_number(text: &str) -> (Option<u32>, &str) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || (i < bytes.len() && !bytes[i].is_ascii_whitespace()) {
        return (None, text);
    }
    (text[..i].parse().ok(), text[i..].trim_start())
}

fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let end = keyword.len();
    if text.len() >= end
        && text[..end].eq_ignore_ascii_case(keyword)
        && text[end..].starts_with(char::is_whitespace)
    {
        Some(&text[end..])
    } else {
        None
    }
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text[1..text.len() - 1].to_string()
    } else {
        text.to_string()
    }
}

use crate::ast::{CaseTest, Expr, Stmt};
use crate::parser::{parse_program, Line, Program};

/// Shifts all line numbers in `program` by `shift`, rewriting
/// GOTO/GOSUB/RESTORE line references that point inside the program.
/// Used so merged libraries never collide with main-program lines
/// (the parser deduplicates by line number).
/// Shift needed to merge `library` without collisions: 0 when no
/// library line number is already taken (preserving main->library
/// line references), else enough to lift it above everything seen.
fn collision_shift(
    library: &Program,
    taken: &std::collections::HashSet<u32>,
    existing_max: u32,
) -> u32 {
    if library
        .lines
        .iter()
        .any(|line| taken.contains(&line.number))
    {
        existing_max.saturating_add(1000)
    } else {
        0
    }
}

fn renumber_program(program: &mut Program, shift: u32) {
    if shift == 0 {
        return;
    }
    let numbers: std::collections::HashSet<u32> =
        program.lines.iter().map(|line| line.number).collect();
    for line in &mut program.lines {
        line.number = line.number.saturating_add(shift);
        for stmt in Rc::make_mut(&mut line.statements).iter_mut() {
            renumber_stmt(stmt, &numbers, shift);
        }
    }
}

fn renumber_stmt(stmt: &mut Stmt, numbers: &std::collections::HashSet<u32>, shift: u32) {
    match stmt {
        Stmt::Goto(n) | Stmt::Gosub(n) => {
            if numbers.contains(n) {
                *n = n.saturating_add(shift);
            }
        }
        Stmt::Restore(Some(Expr::Number(value))) => {
            if value.fract() == 0.0 && *value >= 0.0 && numbers.contains(&(*value as u32)) {
                *value += shift as f64;
            }
        }
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            for nested in then_body.iter_mut().chain(else_body.iter_mut()) {
                renumber_stmt(nested, numbers, shift);
            }
        }
        Stmt::When { body, .. } | Stmt::Otherwise { body } => {
            for nested in body.iter_mut() {
                renumber_stmt(nested, numbers, shift);
            }
        }
        Stmt::OnError { handler, .. } => {
            for nested in handler.iter_mut() {
                renumber_stmt(nested, numbers, shift);
            }
        }
        Stmt::OnDispatch { targets, .. } => {
            for target in targets.iter_mut() {
                if let Expr::Number(value) = target {
                    if value.fract() == 0.0 && *value >= 0.0 && numbers.contains(&(*value as u32)) {
                        *value += shift as f64;
                    }
                }
            }
        }
        Stmt::ElseWithIf(inner) => renumber_stmt(inner, numbers, shift),
        _ => {}
    }
}

fn load_program_file(path: &Path, what: &str) -> Result<Program> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| BasicError::new(format!("Cannot load {what} {path:?}: {error}")))?;
    parse_program(&text)
}

pub fn merge_library_program(program: Program, base: &Path) -> Result<Program> {
    let mut stack = Vec::new();
    merge_library_program_inner(program, base, &mut stack)
}

fn merge_library_program_inner(
    mut program: Program,
    base: &Path,
    stack: &mut Vec<PathBuf>,
) -> Result<Program> {
    let mut extra: Vec<Line> = Vec::new();
    let mut existing_max = program
        .lines
        .iter()
        .map(|line| line.number)
        .max()
        .unwrap_or(0);
    let mut taken: std::collections::HashSet<u32> =
        program.lines.iter().map(|line| line.number).collect();
    for line in &mut program.lines {
        let mut kept = Vec::new();
        for stmt in (*std::mem::take(&mut line.statements)).iter().cloned() {
            match stmt {
                Stmt::Library(path) => {
                    let path = if Path::new(&path).is_absolute() {
                        PathBuf::from(&path)
                    } else {
                        base.join(&path)
                    };
                    let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                    if stack.contains(&canonical) {
                        return Err(BasicError::new(format!("LIBRARY cycle: {path:?}")));
                    }
                    let library_base = path.parent().unwrap_or_else(|| Path::new("."));
                    let mut library = load_program_file(&path, "library")?;
                    stack.push(canonical);
                    library = merge_library_program_inner(library, library_base, stack)?;
                    stack.pop();
                    let shift = collision_shift(&library, &taken, existing_max);
                    renumber_program(&mut library, shift);
                    for line in &library.lines {
                        taken.insert(line.number);
                        existing_max = existing_max.max(line.number);
                    }
                    extra.extend(library.lines);
                }
                other => kept.push(other),
            }
        }
        line.statements = Rc::new(kept);
    }
    program.lines.retain(|line| !line.statements.is_empty());
    program.lines.extend(extra);
    program.lines.sort_by_key(|line| line.number);
    for pair in program.lines.windows(2) {
        if pair[0].number == pair[1].number {
            return Err(BasicError::new(format!(
                "LIBRARY line number collision at {}",
                pair[0].number
            )));
        }
    }
    Ok(program)
}

pub fn merge_use_program(mut program: Program, base: &Path) -> Result<Program> {
    let mut extra = Vec::new();
    let mut existing_max = program
        .lines
        .iter()
        .map(|line| line.number)
        .max()
        .unwrap_or(0);
    let mut taken: std::collections::HashSet<u32> =
        program.lines.iter().map(|line| line.number).collect();
    for line in &mut program.lines {
        let mut kept = Vec::new();
        for stmt in (*std::mem::take(&mut line.statements)).iter().cloned() {
            match stmt {
                Stmt::Use { path, alias } => {
                    let path = if Path::new(&path).is_absolute() {
                        PathBuf::from(&path)
                    } else {
                        base.join(&path)
                    };
                    let library_base = path.parent().unwrap_or_else(|| Path::new("."));
                    let mut library = load_program_file(&path, "USE")?;
                    library = merge_library_program(library, library_base)?;
                    let mut library =
                        prefix_program(library, &format!("{}_", alias.to_ascii_uppercase()))?;
                    library = merge_use_program(library, library_base)?;
                    let shift = collision_shift(&library, &taken, existing_max);
                    renumber_program(&mut library, shift);
                    for line in &library.lines {
                        taken.insert(line.number);
                        existing_max = existing_max.max(line.number);
                    }
                    extra.extend(library.lines);
                }
                other => kept.push(other),
            }
        }
        line.statements = Rc::new(kept);
    }
    program.lines.retain(|line| !line.statements.is_empty());
    program.lines.extend(extra);
    program.lines.sort_by_key(|line| line.number);
    for pair in program.lines.windows(2) {
        if pair[0].number == pair[1].number {
            return Err(BasicError::new(format!(
                "USE line number collision at {}",
                pair[0].number
            )));
        }
    }
    Ok(program)
}

fn prefix_program(mut program: Program, prefix: &str) -> Result<Program> {
    let names: Vec<String> = program
        .lines
        .iter()
        .flat_map(|line| line.statements.iter())
        .filter_map(|stmt| match stmt {
            Stmt::Def { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    for line in &mut program.lines {
        for stmt in Rc::make_mut(&mut line.statements).iter_mut() {
            rename_stmt(stmt, &names, prefix)?;
        }
    }
    Ok(program)
}

/// Def/call name with the one-word FN/PROC prefix stripped (parser
/// stores def names bare; expression calls keep e.g. `FNSM_ALLOC`).
fn bare_call_name(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    for prefix in ["PROC", "FN"] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    upper
}

fn rename_stmt(stmt: &mut Stmt, names: &[String], prefix: &str) -> Result<()> {
    match stmt {
        Stmt::Def {
            name,
            inline,
            params,
            body,
            ..
        } => {
            for nested in body {
                rename_stmt(nested, names, prefix)?;
            }
            *name = format!("{}{}", prefix, name);
            params.iter_mut().for_each(|param| {
                if names.iter().any(|n| n.eq_ignore_ascii_case(param)) {
                    *param = format!("{}{}", prefix, param);
                }
            });
            if let Some(expr) = inline {
                rename_expr(expr, names, prefix)?;
            }
        }
        Stmt::ProcCall { name, args, .. } => {
            if names
                .iter()
                .any(|n| bare_call_name(n) == bare_call_name(name))
            {
                *name = format!("{}{}", prefix, bare_call_name(name));
            }
            for arg in args {
                rename_expr(arg, names, prefix)?;
            }
        }
        Stmt::Print { items, .. } => {
            for item in items {
                rename_expr(&mut item.expr, names, prefix)?;
            }
        }
        Stmt::Assign { indices, value, .. } => {
            for index in indices {
                rename_expr(index, names, prefix)?;
            }
            rename_expr(value, names, prefix)?;
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            rename_expr(cond, names, prefix)?;
            for nested in then_body.iter_mut().chain(else_body.iter_mut()) {
                rename_stmt(nested, names, prefix)?;
            }
        }
        Stmt::IfBlock { cond } => rename_expr(cond, names, prefix)?,
        Stmt::For {
            start, end, step, ..
        } => {
            rename_expr(start, names, prefix)?;
            rename_expr(end, names, prefix)?;
            if let Some(step) = step {
                rename_expr(step, names, prefix)?;
            }
        }
        Stmt::While(expr) | Stmt::Until(expr) => rename_expr(expr, names, prefix)?,
        Stmt::Dim(defs) => {
            for (_, dims) in defs {
                for dim in dims {
                    rename_expr(dim, names, prefix)?;
                }
            }
        }
        Stmt::OnError { handler, .. } => {
            for nested in handler {
                rename_stmt(nested, names, prefix)?;
            }
        }
        Stmt::OnDispatch { index, targets, .. } => {
            rename_expr(index, names, prefix)?;
            for target in targets {
                rename_expr(target, names, prefix)?;
            }
        }
        Stmt::ElseWithIf(inner) => rename_stmt(inner, names, prefix)?,
        Stmt::HwCall(args) => {
            for arg in args {
                rename_expr(arg, names, prefix)?;
            }
        }
        Stmt::BputHash { channel, bytes } => {
            rename_expr(channel, names, prefix)?;
            for byte in bytes {
                rename_expr(byte, names, prefix)?;
            }
        }
        Stmt::PtrHashAssign { channel, value } => {
            rename_expr(channel, names, prefix)?;
            rename_expr(value, names, prefix)?;
        }
        Stmt::GetHash {
            channel, indices, ..
        } => {
            rename_expr(channel, names, prefix)?;
            for index in indices {
                rename_expr(index, names, prefix)?;
            }
        }
        Stmt::PutHash { channel, value } => {
            rename_expr(channel, names, prefix)?;
            rename_expr(value, names, prefix)?;
        }
        Stmt::Error { code, message } => {
            if let Some(code) = code {
                rename_expr(code, names, prefix)?;
            }
            rename_expr(message, names, prefix)?;
        }
        Stmt::Case(expr) => rename_expr(expr, names, prefix)?,
        Stmt::When { tests, body } => {
            for test in tests {
                match test {
                    CaseTest::Value(expr) => rename_expr(expr, names, prefix)?,
                    CaseTest::Range(a, b) => {
                        rename_expr(a, names, prefix)?;
                        rename_expr(b, names, prefix)?;
                    }
                    CaseTest::Compare(_, expr) => rename_expr(expr, names, prefix)?,
                }
            }
            for nested in body {
                rename_stmt(nested, names, prefix)?;
            }
        }
        Stmt::Otherwise { body } => {
            for nested in body {
                rename_stmt(nested, names, prefix)?;
            }
        }
        Stmt::ReturnValue(expr) | Stmt::Restore(Some(expr)) => rename_expr(expr, names, prefix)?,
        Stmt::Data(values) => {
            for value in values {
                rename_expr(value, names, prefix)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn rename_expr(expr: &mut Expr, names: &[String], prefix: &str) -> Result<()> {
    match expr {
        Expr::Call(name, args) => {
            if names
                .iter()
                .any(|n| bare_call_name(n) == bare_call_name(name))
            {
                *name = format!("{}{}", prefix, bare_call_name(name));
            }
            for arg in args {
                rename_expr(arg, names, prefix)?;
            }
        }
        Expr::Unary(_, value) => rename_expr(value, names, prefix)?,
        Expr::Binary(_, left, right) => {
            rename_expr(left, names, prefix)?;
            rename_expr(right, names, prefix)?;
        }
        _ => {}
    }
    Ok(())
}

pub fn _lines(program: &Program) -> Vec<&Line> {
    program.lines.iter().collect()
}
