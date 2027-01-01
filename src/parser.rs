// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use alloc::collections::BTreeMap;
use alloc::rc::Rc;

#[cfg(not(feature = "std"))]
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

use crate::ast::{BinOp, CaseTest, EventHandler, Expr, PrintItem, PrintSep, ScreenOp, Stmt, UnOp};
use crate::error::{BasicError, Result};
use crate::lexer::{lex_line, Token};

#[derive(Debug, Clone)]
pub struct Line {
    pub number: u32,
    /// Shared ownership so span execution can iterate a line's
    /// statements without cloning the Vec on every entry (loops
    /// re-enter spans per iteration).
    pub statements: Rc<Vec<Stmt>>,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub lines: Vec<Line>,
    pub source: String,
}

impl Program {
    pub fn index_of(&self, number: u32) -> Option<usize> {
        self.lines
            .binary_search_by_key(&number, |line| line.number)
            .ok()
    }

    pub fn line_number(&self, index: usize) -> Option<u32> {
        self.lines.get(index).map(|line| line.number)
    }
}

pub fn parse_program(source: &str) -> Result<Program> {
    let mut map: BTreeMap<u32, Rc<Vec<Stmt>>> = BTreeMap::new();
    let mut auto_line = 10u32;
    let mut asm_state: Option<(u32, Option<Expr>, Vec<String>)> = None;

    for raw in source.lines() {
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        let (number, body) = split_line_number(text);
        let number = match number {
            Some(n) => {
                auto_line = n.saturating_add(10);
                n
            }
            None => {
                let n = auto_line;
                auto_line = auto_line.saturating_add(10);
                n
            }
        };
        // ASM blocks collect raw source lines until ENDASM (the BASIC lexer
        // cannot tokenize assembler syntax such as $hex operands).
        let trimmed = body.trim();
        let first_word = trimmed.split_whitespace().next().unwrap_or("");
        if asm_state.is_some() {
            if first_word.eq_ignore_ascii_case("ENDASM") {
                let (start, addr, lines) = asm_state.take().unwrap();
                map.insert(start, Rc::new(vec![Stmt::Asm { addr, lines }]));
            } else if !trimmed.is_empty() {
                if let Some((_, _, lines)) = &mut asm_state {
                    lines.push(trimmed.to_string());
                }
            }
            continue;
        }
        if first_word.eq_ignore_ascii_case("ASM") {
            let rest = trimmed[first_word.len()..].trim();
            let addr = if rest.is_empty() {
                None
            } else {
                let tokens = lex_line(rest).map_err(|e| at_line(e, number))?;
                Some(parse_all_expr(&tokens).map_err(|e| at_line(e, number))?)
            };
            asm_state = Some((number, addr, Vec::new()));
            continue;
        }
        let tokens = lex_line(body)?;
        if tokens.is_empty() || (tokens.len() == 1 && matches!(tokens[0], Token::Number(_))) {
            // Empty line, or a bare number with no statement (tolerated
            // by the original parser; occurs in shipped libraries).
            map.insert(number, Rc::new(vec![Stmt::Nop]));
            continue;
        }
        let stmts = if tokens.first().is_some_and(|t| {
            t.is_ident("IF") || t.is_ident("WHEN") || t.is_ident("OTHERWISE") || t.is_ident("DEF")
        }) {
            vec![parse_statement(&tokens).map_err(|e| at_line(e, number))?]
        } else {
            let mut out = Vec::new();
            let groups = split_on_colon(&tokens);
            let mut index = 0;
            while index < groups.len() {
                let group = &groups[index];
                if group.is_empty() || (group.len() == 1 && matches!(group[0], Token::Number(_))) {
                    index += 1;
                    continue;
                }
                // An ON ERROR handler runs to the end of the line:
                // `ON ERROR PRINT "h":END` keeps END in the handler
                // instead of ending the program at registration.
                let is_on_error = group[0].is_ident("ON")
                    && group.get(1).is_some_and(|t| t.is_ident("ERROR"))
                    && !group.get(2).is_some_and(|t| t.is_ident("OFF"));
                // Inline IF mid-line consumes the rest of the line
                // into its THEN/ELSE branches (loops included),
                // exactly as when IF is the line's first statement.
                let is_inline_if = group[0].is_ident("IF")
                    && if_then_pos(group).is_some()
                    && index + 1 < groups.len();
                if is_on_error && index + 1 < groups.len() {
                    let mut merged = group.clone();
                    for rest in &groups[index + 1..] {
                        merged.push(Token::Sym(':'));
                        merged.extend(rest.iter().cloned());
                    }
                    out.push(parse_statement(&merged).map_err(|e| at_line(e, number))?);
                    break;
                }
                // DEF mid-line also consumes the rest of the line
                // into its same-line body (except the FN `=expr`
                // form, whose trailing statements stay siblings).
                let is_def_merge = group[0].is_ident("DEF")
                    && !group.iter().any(|t| t.is_sym('='))
                    && index + 1 < groups.len();
                if is_def_merge {
                    let mut merged = group.clone();
                    for rest in &groups[index + 1..] {
                        merged.push(Token::Sym(':'));
                        merged.extend(rest.iter().cloned());
                    }
                    out.push(parse_statement(&merged).map_err(|e| at_line(e, number))?);
                    break;
                }
                if is_inline_if {
                    let mut merged = group.clone();
                    for rest in &groups[index + 1..] {
                        merged.push(Token::Sym(':'));
                        merged.extend(rest.iter().cloned());
                    }
                    out.push(parse_statement(&merged).map_err(|e| at_line(e, number))?);
                    break;
                }
                out.push(parse_statement(group).map_err(|e| at_line(e, number))?);
                index += 1;
            }
            out
        };
        map.insert(number, Rc::new(stmts));
    }

    if let Some((start, _, _)) = asm_state {
        return Err(at_line(BasicError::new("Mistake"), start));
    }
    let lines = map
        .into_iter()
        .map(|(number, statements)| Line { number, statements })
        .collect();

    Ok(Program {
        lines,
        source: source.to_string(),
    })
}

fn at_line(mut error: BasicError, line: u32) -> BasicError {
    if error.line.is_none() {
        error.line = Some(line);
    }
    error
}

fn split_line_number(text: &str) -> (Option<u32>, &str) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return (None, text);
    }
    if i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        return (None, text);
    }
    let number = text[..i].parse::<u32>().ok();
    (number, text[i..].trim_start())
}

fn split_on_colon(tokens: &[Token]) -> Vec<Vec<Token>> {
    let mut out = Vec::new();
    let mut current = Vec::new();
    for token in tokens {
        if token.is_sym(':') {
            out.push(core::mem::take(&mut current));
        } else {
            current.push(token.clone());
        }
    }
    out.push(current);
    out
}

fn parse_statement(tokens: &[Token]) -> Result<Stmt> {
    if tokens.is_empty() {
        return Ok(Stmt::Nop);
    }
    if tokens[0].is_sym('=') {
        return Ok(Stmt::ReturnValue(parse_all_expr(&tokens[1..])?));
    }
    let head = tokens[0].ident().unwrap_or("").to_ascii_uppercase();
    match head.as_str() {
        "PRINT" => parse_print(tokens),
        "IF" => parse_if(tokens),
        "CASE" => parse_case(tokens),
        "WHEN" => parse_when(tokens),
        "OTHERWISE" => parse_otherwise(tokens),
        "ENDCASE" => Ok(Stmt::EndCase),
        "CLASS" => parse_class(&tokens[1..]),
        "ENDCLASS" => Ok(Stmt::EndClass),
        "PUBLIC" => Ok(Stmt::ClassField {
            private: false,
            names: parse_ident_list(&tokens[1..])?,
        }),
        "SUB" => parse_method_start(&tokens[1..], false),
        "FUNCTION" => parse_method_start(&tokens[1..], true),
        "ENDSUB" => Ok(Stmt::MethodEnd),
        "PROPERTY" => parse_property_start(&tokens[1..]),
        "ENDGET" | "ENDSET" => Ok(Stmt::PropSectionEnd),
        "ENDPROPERTY" => Ok(Stmt::EndProperty),
        "SET" => {
            if tokens.get(1).is_some_and(|t| t.is_sym('(')) {
                let mut parser = Parser::new(&tokens[1..]);
                let params = parse_paren_params(&mut parser)?;
                if parser.eof() {
                    return Ok(Stmt::PropSet { params });
                }
            }
            parse_assignment(tokens)
        }
        "WITH" => Ok(Stmt::With(parse_all_expr(&tokens[1..])?)),
        "ENDWITH" => Ok(Stmt::EndWith),
        "RAISEEVENT" => parse_raise_event(&tokens[1..]),
        "WAIT" => {
            if tokens.len() == 1 {
                Ok(Stmt::Wait)
            } else {
                parse_assignment(tokens)
            }
        }
        "MODE" => Ok(Stmt::Mode(parse_all_expr(&tokens[1..])?)),
        "CLG" => Ok(Stmt::Clg),
        "CHAIN" if tokens.len() > 1 && !tokens[1].is_sym('=') => {
            Ok(Stmt::Chain(parse_all_expr(&tokens[1..])?))
        }
        // Screen statements. `NAME = ...` stays an assignment so older
        // programs that used these words as variables still parse.
        "CLS" | "COLOUR" | "COLOR" | "TINT" | "SOUND" | "ENVELOPE" | "VOICE" | "FRAMEBEGIN"
        | "FRAMEEND" | "WIDTH"
            if !tokens.get(1).is_some_and(|t| t.is_sym('=')) =>
        {
            let op = match head.as_str() {
                "CLS" => ScreenOp::Cls,
                "COLOUR" | "COLOR" => ScreenOp::Colour,
                "TINT" => ScreenOp::Tint,
                "SOUND" => ScreenOp::Sound,
                "ENVELOPE" | "VOICE" => ScreenOp::Envelope,
                "FRAMEBEGIN" => ScreenOp::FrameBegin,
                "WIDTH" => ScreenOp::Width,
                _ => ScreenOp::FrameEnd,
            };
            let args = if tokens.len() > 1 {
                parse_expr_list(&tokens[1..])?
            } else {
                Vec::new()
            };
            let arity_ok = match op {
                ScreenOp::Cls | ScreenOp::FrameBegin | ScreenOp::FrameEnd => args.is_empty(),
                ScreenOp::Colour | ScreenOp::Width => args.len() == 1,
                ScreenOp::Line => args.len() == 4,
                ScreenOp::Tint => args.len() == 4,
                ScreenOp::Sound | ScreenOp::Envelope => !args.is_empty(),
            };
            if !arity_ok {
                return Err(BasicError::new("Mistake"));
            }
            Ok(Stmt::Screen(op, args))
        }
        "GCOL" => {
            let values = parse_expr_list(&tokens[1..])?;
            match values.len() {
                1 => Ok(Stmt::Gcol {
                    mode: None,
                    colour: values.into_iter().next().unwrap(),
                }),
                2 => {
                    let mut iter = values.into_iter();
                    let mode = iter.next().unwrap();
                    Ok(Stmt::Gcol {
                        mode: Some(Box::new(mode)),
                        colour: iter.next().unwrap(),
                    })
                }
                _ => Err(BasicError::new("Mistake")),
            }
        }
        "MOVE" => {
            let (x, y) = expr_pair(&tokens[1..])?;
            Ok(Stmt::Move { x, y })
        }
        "DRAW" => {
            let (x, y) = expr_pair(&tokens[1..])?;
            Ok(Stmt::Draw { x, y })
        }
        "PLOT" => {
            let (k, x, y) = expr_triple(&tokens[1..])?;
            Ok(Stmt::Plot { k, x, y })
        }
        "FILL" => {
            let (x, y) = expr_pair(&tokens[1..])?;
            Ok(Stmt::Fill { x, y })
        }
        "CIRCLE" => {
            let (x, y, r) = expr_triple(&tokens[1..])?;
            Ok(Stmt::Circle { x, y, r })
        }
        "ELLIPSE" => {
            let values = parse_expr_list(&tokens[1..])?;
            if values.len() != 3 && values.len() != 4 {
                return Err(BasicError::new("Mistake"));
            }
            let mut iter = values.into_iter();
            Ok(Stmt::Ellipse {
                x: iter.next().unwrap(),
                y: iter.next().unwrap(),
                a: iter.next().unwrap(),
                b: iter.next().unwrap(),
            })
        }
        "RECTANGLE" => {
            let values = parse_expr_list(&tokens[1..])?;
            if values.len() != 4 && values.len() != 5 {
                return Err(BasicError::new("Mistake"));
            }
            let mut iter = values.into_iter();
            let x = iter.next().unwrap();
            let y = iter.next().unwrap();
            let w = iter.next().unwrap();
            let h = iter.next().unwrap();
            Ok(Stmt::Rectangle {
                x,
                y,
                w,
                h,
                filled: iter.next().map(Box::new),
            })
        }
        "ORIGIN" => {
            let (x, y) = expr_pair(&tokens[1..])?;
            Ok(Stmt::Origin { x, y })
        }
        "SWAP" => parse_swap(tokens),
        "ON" => parse_on(tokens),
        "ERROR" => parse_error(tokens),
        "LOCAL" => parse_local(tokens, false),
        "PRIVATE" => parse_local(tokens, true),
        "ELSE" => {
            if tokens.get(1).is_some_and(|t| t.is_ident("IF")) {
                Ok(Stmt::ElseWithIf(Box::new(parse_if(&tokens[1..])?)))
            } else {
                Ok(Stmt::Else)
            }
        }
        "ENDIF" => Ok(Stmt::EndIf),
        "EXIT" => {
            let kind = tokens
                .get(1)
                .and_then(|t| t.ident())
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| "PROC".to_string());
            Ok(Stmt::Exit(kind))
        }
        "FOR" => parse_for(tokens),
        "NEXT" => {
            // NEXT [var[, var...]] - one Stmt::Next per variable is
            // modelled as a single multi-var statement.
            let mut vars = Vec::new();
            let mut pos = 1;
            while let Some(name) = tokens.get(pos).and_then(|t| t.ident()) {
                vars.push(name.to_string());
                pos += 1;
                if tokens.get(pos).is_some_and(|t| t.is_sym(',')) {
                    pos += 1;
                } else {
                    break;
                }
            }
            Ok(Stmt::Next(vars))
        }
        "WHILE" => Ok(Stmt::While(parse_all_expr(&tokens[1..])?)),
        "ENDWHILE" => Ok(Stmt::EndWhile),
        "REPEAT" => Ok(Stmt::Repeat),
        "UNTIL" => Ok(Stmt::Until(parse_all_expr(&tokens[1..])?)),
        "GOTO" => Ok(Stmt::Goto(parse_line_number_expr(&tokens[1..])?)),
        "GOSUB" => Ok(Stmt::Gosub(parse_line_number_expr(&tokens[1..])?)),
        "RETURN" => Ok(Stmt::Return),
        "END" => Ok(Stmt::End),
        "STOP" => Ok(Stmt::Stop),
        "DIM" => parse_dim(&tokens[1..]),
        "INPUT" => parse_input(&tokens[1..]),
        "HW" => parse_hw_call(tokens),
        "HWCLOSE" => Ok(Stmt::HwClose(parse_all_expr(&tokens[1..])?)),
        "RANDOMIZE" => {
            if tokens.len() == 1 {
                Ok(Stmt::Randomize(None))
            } else {
                Ok(Stmt::Randomize(Some(parse_all_expr(&tokens[1..])?)))
            }
        }
        "VDU" => parse_vdu(tokens),
        "PTR" => {
            if tokens.get(1).is_some_and(|t| t.is_sym('#')) {
                parse_ptr_hash_assign(tokens)
            } else {
                parse_assignment(tokens)
            }
        }
        "BPUT" => parse_bput(tokens),
        "GET" => {
            if tokens.len() == 1 {
                Ok(Stmt::PropGet)
            } else if tokens.get(1).is_some_and(|t| t.is_sym('#')) {
                parse_get_hash(tokens)
            } else {
                parse_assignment(tokens)
            }
        }
        "PUT" => {
            if tokens.get(1).is_some_and(|t| t.is_sym('#')) {
                parse_put_hash(tokens)
            } else {
                parse_assignment(tokens)
            }
        }
        "LINE" if !tokens.get(1).is_some_and(|t| t.is_ident("INPUT")) => {
            // LINE x1,y1,x2,y2 (graphics); LINE INPUT is below.
            let args = parse_expr_list(&tokens[1..])?;
            if args.len() != 4 {
                return Err(BasicError::new("Mistake"));
            }
            Ok(Stmt::Screen(ScreenOp::Line, args))
        }
        "LINE" => parse_line_input(tokens),
        "CLOSE" => parse_close(&tokens[1..]),
        "CPU" => parse_cpu(tokens),
        "CALL" => Ok(Stmt::Call(parse_all_expr(&tokens[1..])?)),
        "DEF" => parse_def(&tokens[1..]),
        "ENDPROC" | "ENDFUNCTION" => Ok(Stmt::EndDef),
        "DATA" => parse_data(&tokens[1..]),
        "READ" => parse_read(&tokens[1..]),
        "RESTORE" => parse_restore(&tokens[1..]),
        "LIBRARY" => parse_library(&tokens[1..]),
        "USE" => parse_use(&tokens[1..]),
        "PROC" => parse_proc_call(tokens),
        "LET" => parse_assignment(&tokens[1..]),
        "=" => Ok(Stmt::ReturnValue(parse_all_expr(tokens)?)),
        "REM" => Ok(Stmt::Nop),
        _ if head.starts_with("PROC") => parse_proc_call(tokens),
        _ if tokens.get(1).is_some_and(|t| t.is_sym('.'))
            && !tokens.get(3).is_some_and(|t| t.is_sym('=')) =>
        {
            parse_member_proc_call(tokens)
        }
        _ => parse_assignment(tokens),
    }
}

fn parse_def(tokens: &[Token]) -> Result<Stmt> {
    let Some(first) = tokens.first().and_then(|t| t.ident()) else {
        return Err(BasicError::new("Mistake"));
    };
    let first_upper = first.to_ascii_uppercase();
    let (kind, mut pos) = if first_upper == "PROC" || first_upper == "FN" {
        (first_upper.clone(), 1)
    } else {
        let kind = if first_upper.starts_with("PROC") {
            "PROC".to_string()
        } else if first_upper.starts_with("FN") {
            "FN".to_string()
        } else {
            return Err(BasicError::new("Mistake"));
        };
        (kind, 0)
    };
    let name = if pos == 0 {
        first_upper
            .strip_prefix(if kind == "FN" { "FN" } else { "PROC" })
            .unwrap_or("")
            .to_string()
    } else {
        tokens
            .get(pos)
            .and_then(|t| t.ident())
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase()
    };
    if pos == 0 {
        pos = 1;
    } else {
        pos += 1;
    }
    let mut parser = Parser::new(&tokens[pos..]);
    let mut params = Vec::new();
    let mut ret_params = Vec::new();
    if parser.accept_sym('(') && !parser.accept_sym(')') {
        loop {
            let is_ret = parser.accept_word("RETURN");
            let param = parser
                .next_ident()
                .ok_or_else(|| BasicError::new("Mistake"))?
                .to_ascii_uppercase();
            if is_ret {
                ret_params.push(param.clone());
            }
            params.push(param);
            if parser.accept_sym(',') {
                continue;
            }
            parser.expect_sym(')')?;
            break;
        }
    }
    let inline = if parser.accept_sym('=') {
        Some(parser.parse_expr()?)
    } else {
        None
    };
    let body = if inline.is_none() && !parser.eof() {
        parse_inline(parser.tokens_at())?
    } else {
        Vec::new()
    };
    Ok(Stmt::Def {
        name,
        params,
        ret_params,
        is_fn: kind == "FN",
        inline,
        body,
    })
}

fn parse_proc_call(tokens: &[Token]) -> Result<Stmt> {
    let Some(first) = tokens.first().and_then(|t| t.ident()) else {
        return Err(BasicError::new("Mistake"));
    };
    let first_upper = first.to_ascii_uppercase();
    let (name, pos) = if first_upper == "PROC" {
        (
            tokens
                .get(1)
                .and_then(|t| t.ident())
                .ok_or_else(|| BasicError::new("Mistake"))?
                .to_ascii_uppercase(),
            2,
        )
    } else if let Some(rest) = first_upper.strip_prefix("PROC") {
        (rest.to_string(), 1)
    } else {
        return Err(BasicError::new("Mistake"));
    };
    let mut parser = Parser::new(&tokens[pos..]);
    let (args, ret_args) = if parser.accept_sym('(') {
        let mut args = Vec::new();
        let mut ret_args = Vec::new();
        if !parser.accept_sym(')') {
            loop {
                if parser.accept_word("RETURN") {
                    let caller = parser
                        .next_ident()
                        .ok_or_else(|| BasicError::new("Mistake"))?
                        .to_ascii_uppercase();
                    args.push(Expr::Number(0.0));
                    ret_args.push(Some(caller));
                } else {
                    args.push(parser.parse_expr()?);
                    ret_args.push(None);
                }
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
        (args, ret_args)
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(Stmt::ProcCall {
        name,
        args,
        ret_args,
    })
}

fn parse_data(tokens: &[Token]) -> Result<Stmt> {
    let mut values = Vec::new();
    let mut parser = Parser::new(tokens);
    while !parser.eof() {
        if parser.accept_sym(',') {
            continue;
        }
        let sign = if parser.accept_sym('-') { -1.0 } else { 1.0 };
        let value = match parser.peek() {
            Some(Token::Number(n)) => {
                parser.pos += 1;
                Expr::Number(n * sign)
            }
            Some(Token::Str(s)) => {
                parser.pos += 1;
                Expr::Str(s.clone())
            }
            Some(Token::Ident(s)) => {
                parser.pos += 1;
                Expr::Str(s.clone())
            }
            _ => return Err(BasicError::new("Mistake")),
        };
        values.push(value);
    }
    Ok(Stmt::Data(values))
}

fn parse_read(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let mut names = Vec::new();
    loop {
        let name = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        names.push(name);
        if !parser.accept_sym(',') {
            break;
        }
    }
    Ok(Stmt::Read(names))
}

fn parse_use(tokens: &[Token]) -> Result<Stmt> {
    let Token::Str(path) = tokens.first().ok_or_else(|| BasicError::new("Mistake"))? else {
        return Err(BasicError::new("Mistake"));
    };
    if !tokens.get(1).is_some_and(|t| t.is_ident("AS")) {
        return Err(BasicError::new("Mistake"));
    }
    let alias = tokens
        .get(2)
        .and_then(|t| t.ident())
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    Ok(Stmt::Use {
        path: path.clone(),
        alias,
    })
}

fn parse_member_proc_call(tokens: &[Token]) -> Result<Stmt> {
    let alias = tokens
        .first()
        .and_then(|t| t.ident())
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    if !tokens.get(1).is_some_and(|t| t.is_sym('.')) {
        return Err(BasicError::new("Mistake"));
    }
    let member = tokens
        .get(2)
        .and_then(|t| t.ident())
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let mut parser = Parser::new(&tokens[3..]);
    let args = if parser.accept_sym('(') {
        let mut args = Vec::new();
        if !parser.accept_sym(')') {
            loop {
                args.push(parser.parse_expr()?);
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
        args
    } else {
        Vec::new()
    };
    let ret_args = vec![None; args.len()];
    Ok(Stmt::ProcCall {
        name: format!("{}.{}", alias, member),
        args,
        ret_args,
    })
}

fn parse_library(tokens: &[Token]) -> Result<Stmt> {
    let Some(token) = tokens.first() else {
        return Err(BasicError::new("Mistake"));
    };
    let path = match token {
        Token::Str(path) => path.clone(),
        Token::Ident(path) => path.clone(),
        _ => return Err(BasicError::new("Mistake")),
    };
    Ok(Stmt::Library(path))
}

fn parse_restore(tokens: &[Token]) -> Result<Stmt> {
    if tokens.len() == 1 && tokens[0].is_ident("ERROR") {
        Ok(Stmt::RestoreError)
    } else if tokens.is_empty() {
        Ok(Stmt::Restore(None))
    } else {
        Ok(Stmt::Restore(Some(parse_all_expr(tokens)?)))
    }
}

fn parse_on(tokens: &[Token]) -> Result<Stmt> {
    if tokens.get(1).is_some_and(|t| t.is_ident("EVENT")) {
        return parse_on_event(tokens);
    }
    if !tokens.get(1).is_some_and(|t| t.is_ident("ERROR")) {
        // ON expr GOTO/GOSUB target,...
        let mut parser = Parser::new(&tokens[1..]);
        let index = parser.parse_expr()?;
        let keyword = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        let gosub = match keyword.as_str() {
            "GOTO" => false,
            "GOSUB" => true,
            _ => return Err(BasicError::new("Mistake")),
        };
        let mut targets = Vec::new();
        loop {
            targets.push(parser.parse_expr()?);
            if !parser.accept_sym(',') {
                break;
            }
        }
        return Ok(Stmt::OnDispatch {
            index: Box::new(index),
            gosub,
            targets,
        });
    }
    let mut pos = 2;
    if tokens.get(pos).is_some_and(|t| t.is_ident("OFF")) {
        return Ok(Stmt::OnErrorOff);
    }
    let local = tokens.get(pos).is_some_and(|t| t.is_ident("LOCAL"));
    if local {
        pos += 1;
    }
    if pos >= tokens.len() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(Stmt::OnError {
        handler: parse_inline(&tokens[pos..])?,
        local,
    })
}

/// `ON EVENT id GOSUB|GOTO line`, `ON EVENT id PROCname[(params)]`,
/// or `ON EVENT id obj.method[(data)]`.
fn parse_on_event(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[2..]);
    let id = parser.parse_expr()?;
    // Instance-method binding: obj '.' member.
    let is_method = parser.peek().is_some_and(|t| t.ident().is_some())
        && parser
            .tokens
            .get(parser.pos + 1)
            .is_some_and(|t| t.is_sym('.'));
    if is_method {
        let obj = parser.next_ident().unwrap().to_ascii_uppercase();
        parser.expect_sym('.')?;
        let member = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        let mut wants_data = false;
        if parser.peek().is_some_and(|t| t.is_sym('(')) {
            let params = parse_paren_params(&mut parser)?;
            if params.len() > 1 {
                return Err(BasicError::new("Mistake"));
            }
            wants_data = !params.is_empty();
        }
        return Ok(Stmt::OnEvent {
            id,
            handler: EventHandler::Method {
                obj,
                member,
                wants_data,
            },
        });
    }
    let keyword = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    if keyword == "GOSUB" || keyword == "GOTO" {
        let line = parser.parse_expr()?;
        let line = match line {
            Expr::Number(n) if n >= 0.0 => n as u32,
            _ => return Err(BasicError::new("Mistake")),
        };
        return Ok(Stmt::OnEvent {
            id,
            handler: if keyword == "GOSUB" {
                EventHandler::Gosub(line)
            } else {
                EventHandler::Goto(line)
            },
        });
    }
    let name = if keyword == "PROC" {
        parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase()
    } else if let Some(rest) = keyword.strip_prefix("PROC") {
        if rest.is_empty() {
            return Err(BasicError::new("Mistake"));
        }
        rest.to_string()
    } else {
        return Err(BasicError::new("Mistake"));
    };
    let params = if parser.peek().is_some_and(|t| t.is_sym('(')) {
        parse_paren_params(&mut parser)?
    } else {
        Vec::new()
    };
    Ok(Stmt::OnEvent {
        id,
        handler: EventHandler::Proc { name, params },
    })
}

fn parse_raise_event(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let id = parser.parse_expr()?;
    let data = if parser.accept_sym(',') {
        Some(Box::new(parser.parse_expr()?))
    } else {
        None
    };
    Ok(Stmt::RaiseEvent { id, data })
}

fn parse_expr_list(tokens: &[Token]) -> Result<Vec<Expr>> {
    let mut parser = Parser::new(tokens);
    let mut values = Vec::new();
    if !parser.eof() {
        loop {
            values.push(parser.parse_expr()?);
            if !parser.accept_sym(',') {
                break;
            }
        }
    }
    Ok(values)
}

fn expr_pair(tokens: &[Token]) -> Result<(Expr, Expr)> {
    let mut values = parse_expr_list(tokens)?.into_iter();
    match (values.next(), values.next(), values.next()) {
        (Some(x), Some(y), None) => Ok((x, y)),
        _ => Err(BasicError::new("Mistake")),
    }
}

fn expr_triple(tokens: &[Token]) -> Result<(Expr, Expr, Expr)> {
    let mut values = parse_expr_list(tokens)?.into_iter();
    match (values.next(), values.next(), values.next(), values.next()) {
        (Some(x), Some(y), Some(z), None) => Ok((x, y, z)),
        _ => Err(BasicError::new("Mistake")),
    }
}

fn parse_ident_list(tokens: &[Token]) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for token in tokens {
        if let Some(name) = token.ident() {
            names.push(name.to_ascii_uppercase());
        }
    }
    Ok(names)
}

/// Parses `(a,b,...)` at the current position as bare parameter
/// names (uppercased). The opening '(' must be next.
fn parse_paren_params(parser: &mut Parser) -> Result<Vec<String>> {
    parser.expect_sym('(')?;
    let mut params = Vec::new();
    if parser.accept_sym(')') {
        return Ok(params);
    }
    loop {
        let param = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        params.push(param);
        if parser.accept_sym(',') {
            continue;
        }
        parser.expect_sym(')')?;
        break;
    }
    Ok(params)
}

/// Parses a dotted name (`Outer.Inner`) of one or more identifiers.
fn parse_dotted_name(parser: &mut Parser) -> Result<String> {
    let first = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let mut name = first;
    while parser.accept_sym('.') {
        let part = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        name = format!("{name}.{part}");
    }
    Ok(name)
}

fn parse_class(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let mut parent = None;
    let mut implements = Vec::new();
    while !parser.eof() {
        if parser.accept_word("INHERITS") || parser.accept_word("EXTENDS") {
            parent = Some(parse_dotted_name(&mut parser)?);
        } else if parser.accept_word("IMPLEMENTS") {
            while let Some(iface) = parser.next_ident() {
                implements.push(iface.to_ascii_uppercase());
                if !parser.accept_sym(',') {
                    break;
                }
            }
        } else if parser.accept_sym('(') {
            // CLASS Name(Parent) spelling.
            if let Some(ident) = parser.next_ident() {
                parent = Some(ident.to_ascii_uppercase());
            }
            while !parser.eof() && !parser.accept_sym(')') {
                parser.pos += 1;
            }
        } else {
            return Err(BasicError::new("Mistake"));
        }
    }
    Ok(Stmt::Class {
        name,
        parent,
        implements,
    })
}

fn parse_method_start(tokens: &[Token], is_fn: bool) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let params = if parser.peek().is_some_and(|t| t.is_sym('(')) {
        parse_paren_params(&mut parser)?
    } else {
        Vec::new()
    };
    Ok(Stmt::MethodStart {
        name,
        params,
        is_fn,
    })
}

fn parse_property_start(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let params = if parser.peek().is_some_and(|t| t.is_sym('(')) {
        parse_paren_params(&mut parser)?
    } else {
        Vec::new()
    };
    Ok(Stmt::PropertyStart { name, params })
}

fn parse_error(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    if parser.eof() {
        return Err(BasicError::new("Mistake"));
    }
    let code = parser.parse_expr()?;
    let message = if parser.accept_sym(',') {
        parser.parse_expr()?
    } else {
        Expr::Str("Error".to_string())
    };
    Ok(Stmt::Error {
        code: Some(code),
        message,
    })
}

fn parse_case(tokens: &[Token]) -> Result<Stmt> {
    let Some(of_index) = tokens.iter().position(|t| t.is_ident("OF")) else {
        return Err(BasicError::new("Mistake"));
    };
    let expr = parse_all_expr(&tokens[1..of_index])?;
    Ok(Stmt::Case(expr))
}

fn parse_when(tokens: &[Token]) -> Result<Stmt> {
    let (tests, body) = split_clause_body(&tokens[1..]);
    Ok(Stmt::When {
        tests: parse_case_tests(&tests)?,
        body: parse_inline(&body)?,
    })
}

fn parse_otherwise(tokens: &[Token]) -> Result<Stmt> {
    // `OTHERWISE PRINT "x"` (no colon) and `OTHERWISE:PRINT "x"`
    // both put the statement in the clause body.
    let body = if tokens[1..].iter().any(|t| t.is_sym(':')) {
        split_clause_body(&tokens[1..]).1
    } else {
        tokens[1..].to_vec()
    };
    Ok(Stmt::Otherwise {
        body: parse_inline(&body)?,
    })
}

fn split_clause_body(tokens: &[Token]) -> (Vec<Token>, Vec<Token>) {
    for (i, token) in tokens.iter().enumerate() {
        if token.is_sym(':') {
            return (tokens[..i].to_vec(), tokens[i + 1..].to_vec());
        }
    }
    (tokens.to_vec(), Vec::new())
}

fn parse_case_tests(tokens: &[Token]) -> Result<Vec<CaseTest>> {
    let mut parser = Parser::new(tokens);
    let mut tests = Vec::new();
    loop {
        if parser.eof() {
            break;
        }
        parser.accept_word("IS");
        let op = match parser.peek() {
            Some(Token::Sym('>')) => Some(BinOp::Gt),
            Some(Token::Sym('<')) => Some(BinOp::Lt),
            Some(Token::Sym('=')) => Some(BinOp::Eq),
            Some(Token::Op(s)) if s == ">=" => Some(BinOp::Ge),
            Some(Token::Op(s)) if s == "<=" => Some(BinOp::Le),
            Some(Token::Op(s)) if s == "<>" => Some(BinOp::Ne),
            _ => None,
        };
        if let Some(op) = op {
            parser.pos += 1;
            tests.push(CaseTest::Compare(op, parser.parse_expr()?));
        } else {
            let first = parser.parse_expr()?;
            if parser.accept_word("TO") {
                let last = parser.parse_expr()?;
                tests.push(CaseTest::Range(first, last));
            } else {
                tests.push(CaseTest::Value(first));
            }
        }
        if !parser.accept_sym(',') {
            break;
        }
    }
    if tests.is_empty() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(tests)
}

fn parse_swap(tokens: &[Token]) -> Result<Stmt> {
    fn target(parser: &mut Parser) -> Result<(String, Option<Vec<Expr>>)> {
        let name = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        if parser.accept_sym('(') {
            let mut indices = Vec::new();
            if !parser.accept_sym(')') {
                loop {
                    indices.push(parser.parse_expr()?);
                    if parser.accept_sym(',') {
                        continue;
                    }
                    parser.expect_sym(')')?;
                    break;
                }
            }
            if indices.is_empty() {
                return Err(BasicError::new("Mistake"));
            }
            Ok((name, Some(indices)))
        } else {
            Ok((name, None))
        }
    }

    let mut parser = Parser::new(&tokens[1..]);
    let (a, a_indices) = target(&mut parser)?;
    parser.expect_sym(',')?;
    let (b, b_indices) = target(&mut parser)?;
    match (a_indices, b_indices) {
        (None, None) => Ok(Stmt::Swap(a, b)),
        (Some(left_indices), Some(right_indices)) => Ok(Stmt::SwapArray {
            left_name: a,
            left_indices,
            right_name: b,
            right_indices,
        }),
        _ => Err(BasicError::new("Mistake")),
    }
}

fn parse_local(tokens: &[Token], private: bool) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    let mut names = Vec::new();
    loop {
        let name = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        names.push(name);
        if !parser.accept_sym(',') {
            break;
        }
    }
    Ok(if private {
        Stmt::Private(names)
    } else {
        Stmt::Local(names)
    })
}

fn parse_print(tokens: &[Token]) -> Result<Stmt> {
    if tokens.get(1).is_some_and(|t| t.is_sym('#')) {
        let mut parser = Parser::new(&tokens[2..]);
        let channel = parser.parse_expr()?;
        parser.accept_sym(',');
        let (items, newline) = parse_print_items(parser.tokens_at())?;
        return Ok(Stmt::PrintHash {
            channel,
            items,
            newline,
        });
    }
    let (items, newline) = parse_print_items(&tokens[1..])?;
    Ok(Stmt::Print { items, newline })
}

fn parse_print_items(tokens: &[Token]) -> Result<(Vec<PrintItem>, bool)> {
    let mut parser = Parser::new(tokens);
    let mut items = Vec::new();
    let mut newline = true;
    while !parser.eof() {
        let expr = if parser.peek().is_some_and(|t| t.is_sym('~')) {
            parser.pos += 1;
            Expr::Call("HEXPRINT".to_string(), vec![parser.parse_expr()?])
        } else {
            parser.parse_expr()?
        };
        let sep = if parser.accept_sym(';') {
            PrintSep::Semicolon
        } else if parser.accept_sym(',') {
            PrintSep::Comma
        } else {
            PrintSep::None
        };
        items.push(PrintItem { expr, sep });
        if items.last().is_some_and(|i| i.sep == PrintSep::None) {
            break;
        }
        if parser.eof() {
            newline = false;
            break;
        }
    }
    Ok((items, newline))
}

fn parse_close(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    parser.accept_sym('#');
    let channel = parser
        .parse_expr()
        .map_err(|_| BasicError::new("Mistake"))?;
    Ok(Stmt::CloseHash(channel))
}

fn parse_cpu(tokens: &[Token]) -> Result<Stmt> {
    let rest = &tokens[1..];
    if rest.is_empty() {
        return Ok(Stmt::Cpu(None));
    }
    let mut name = String::new();
    for token in rest {
        match token {
            Token::Ident(s) => name.push_str(s),
            Token::Number(n) => name.push_str(&crate::value::format_number(*n)),
            Token::Sym(c) => name.push(*c),
            Token::Op(s) => name.push_str(s),
            Token::Str(s) => name.push_str(s),
        }
    }
    Ok(Stmt::Cpu(Some(name.to_ascii_uppercase())))
}

fn parse_if(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    let cond = parser.parse_expr()?;
    parser.expect_word("THEN")?;
    let rest = &tokens[parser.pos + 1..];
    if rest.is_empty() {
        return Ok(Stmt::IfBlock { cond });
    }
    let (then_tokens, else_tokens) = split_else(rest);
    // BBC shorthand: THEN <line number> means GOTO that line.
    let then_line = |tokens: &[Token]| -> Option<Stmt> {
        if tokens.len() == 1 {
            if let Token::Number(n) = &tokens[0] {
                if *n >= 0.0 && *n <= u32::MAX as f64 && *n == (*n as i64) as f64 {
                    return Some(Stmt::Goto(*n as u32));
                }
            }
        }
        None
    };
    let then_body = match then_line(&then_tokens) {
        Some(stmt) => vec![stmt],
        None => parse_inline(&then_tokens)?,
    };
    let else_body = match then_line(&else_tokens) {
        Some(stmt) => vec![stmt],
        None => parse_inline(&else_tokens)?,
    };
    Ok(Stmt::If {
        cond,
        then_body,
        else_body,
    })
}

fn split_else(tokens: &[Token]) -> (Vec<Token>, Vec<Token>) {
    let mut depth = 0i32;
    for (i, token) in tokens.iter().enumerate() {
        if token.is_sym('(') {
            depth += 1;
        } else if token.is_sym(')') {
            depth -= 1;
        } else if depth == 0 && token.is_ident("ELSE") {
            return (tokens[..i].to_vec(), tokens[i + 1..].to_vec());
        }
    }
    (tokens.to_vec(), Vec::new())
}

/// Position of the THEN keyword in an IF statement group, if any.
fn if_then_pos(group: &[Token]) -> Option<usize> {
    group.iter().position(|t| t.is_ident("THEN"))
}

fn parse_inline(tokens: &[Token]) -> Result<Vec<Stmt>> {
    let mut out = Vec::new();
    let groups = split_on_colon(tokens);
    let mut index = 0;
    while index < groups.len() {
        let group = &groups[index];
        if group.is_empty() {
            index += 1;
            continue;
        }
        // ON ERROR handlers extend to the end of the token list
        // (including a following END/ENDPROC), as in line assembly.
        let is_on_error = group[0].is_ident("ON")
            && group.get(1).is_some_and(|t| t.is_ident("ERROR"))
            && !group.get(2).is_some_and(|t| t.is_ident("OFF"));
        if is_on_error && index + 1 < groups.len() {
            let mut merged = group.clone();
            for rest in &groups[index + 1..] {
                merged.push(Token::Sym(':'));
                merged.extend(rest.iter().cloned());
            }
            out.push(parse_statement(&merged)?);
            break;
        }
        // Inline IF consumes the rest of the token list (its
        // THEN/ELSE branches may contain further ':'-separated
        // statements, including loops), mirroring line assembly.
        if group[0].is_ident("IF") && if_then_pos(group).is_some() && index + 1 < groups.len() {
            let mut merged = group.clone();
            for rest in &groups[index + 1..] {
                merged.push(Token::Sym(':'));
                merged.extend(rest.iter().cloned());
            }
            out.push(parse_statement(&merged)?);
            break;
        }
        out.push(parse_statement(group)?);
        index += 1;
    }
    Ok(out)
}

fn parse_for(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    let var = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    parser.expect_sym('=')?;
    let start = parser.parse_expr()?;
    parser.expect_word("TO")?;
    let end = parser.parse_expr()?;
    let step = if parser.accept_word("STEP") {
        Some(parser.parse_expr()?)
    } else {
        None
    };
    Ok(Stmt::For {
        var,
        start,
        end,
        step,
    })
}

fn parse_dim(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let mut defs = Vec::new();
    // BBC-style bare form: DIM name size[, name size...]
    let first_name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    if !parser.peek().is_some_and(|t| t.is_sym('(')) {
        let mut bare = Vec::new();
        let mut name = first_name;
        loop {
            let size = parser.parse_expr()?;
            bare.push((name, size));
            if !parser.accept_sym(',') {
                break;
            }
            name = parser
                .next_ident()
                .ok_or_else(|| BasicError::new("Mistake"))?
                .to_ascii_uppercase();
        }
        return Ok(Stmt::DimBytes(bare));
    }
    loop {
        let name = if defs.is_empty() {
            first_name.clone()
        } else {
            parser
                .next_ident()
                .ok_or_else(|| BasicError::new("Mistake"))?
                .to_ascii_uppercase()
        };
        parser.expect_sym('(')?;
        let mut dims = Vec::new();
        loop {
            dims.push(parser.parse_expr()?);
            if parser.accept_sym(',') {
                continue;
            }
            parser.expect_sym(')')?;
            break;
        }
        defs.push((name, dims));
        if !parser.accept_sym(',') {
            break;
        }
    }
    Ok(Stmt::Dim(defs))
}

fn parse_line_input(tokens: &[Token]) -> Result<Stmt> {
    // LINE INPUT [prompt;] var$  /  LINE INPUT#channel, var$
    // Anything else starting with LINE keeps the previous behaviour.
    if !tokens.get(1).is_some_and(|t| t.is_ident("INPUT")) {
        return parse_assignment(tokens);
    }
    let mut parser = Parser::new(&tokens[2..]);
    let channel = if parser.accept_sym('#') {
        let channel = parser.parse_expr()?;
        parser.accept_sym(',');
        Some(Box::new(channel))
    } else {
        None
    };
    let mut targets = Vec::new();
    while !parser.eof() {
        if let Some(Token::Str(_)) = parser.peek() {
            parser.pos += 1;
            parser.accept_sym(';');
            continue;
        }
        if parser.accept_sym(',') || parser.accept_sym(';') {
            continue;
        }
        let name = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        let mut indices = Vec::new();
        if parser.accept_sym('(') {
            loop {
                indices.push(parser.parse_expr()?);
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
        targets.push((name, indices));
        if !parser.accept_sym(',') {
            break;
        }
    }
    if targets.is_empty() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(Stmt::LineInput { channel, targets })
}

fn parse_hw_call(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    let mut args = Vec::new();
    if parser.accept_sym('(') {
        if !parser.accept_sym(')') {
            loop {
                args.push(parser.parse_expr()?);
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
    } else {
        loop {
            args.push(parser.parse_expr()?);
            if !parser.accept_sym(',') {
                break;
            }
        }
    }
    if args.is_empty() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(Stmt::HwCall(args))
}

fn parse_vdu(tokens: &[Token]) -> Result<Stmt> {
    let stmt = parse_hw_call(tokens)?;
    match stmt {
        Stmt::HwCall(args) => Ok(Stmt::Vdu(args)),
        _ => unreachable!(),
    }
}

fn parse_ptr_hash_assign(tokens: &[Token]) -> Result<Stmt> {
    // tokens: PTR # channel = value
    let mut parser = Parser::new(&tokens[2..]);
    let channel = parser.parse_atom()?;
    parser.expect_sym('=')?;
    let value = parser.parse_expr()?;
    Ok(Stmt::PtrHashAssign {
        channel: Box::new(channel),
        value: Box::new(value),
    })
}

fn parse_bput(tokens: &[Token]) -> Result<Stmt> {
    // BPUT#channel,byte[,byte...]
    let mut parser = Parser::new(&tokens[1..]);
    parser.expect_sym('#')?;
    let channel = parser.parse_expr()?;
    parser.expect_sym(',')?;
    let mut bytes = Vec::new();
    loop {
        bytes.push(parser.parse_expr()?);
        if !parser.accept_sym(',') {
            break;
        }
    }
    Ok(Stmt::BputHash {
        channel: Box::new(channel),
        bytes,
    })
}

fn parse_get_hash(tokens: &[Token]) -> Result<Stmt> {
    // GET#channel,var$
    let mut parser = Parser::new(&tokens[2..]);
    let channel = parser.parse_expr()?;
    parser.expect_sym(',')?;
    let name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let mut indices = Vec::new();
    if parser.accept_sym('(') {
        loop {
            indices.push(parser.parse_expr()?);
            if parser.accept_sym(',') {
                continue;
            }
            parser.expect_sym(')')?;
            break;
        }
    }
    Ok(Stmt::GetHash {
        channel: Box::new(channel),
        name,
        indices,
    })
}

fn parse_put_hash(tokens: &[Token]) -> Result<Stmt> {
    // PUT#channel,string
    let mut parser = Parser::new(&tokens[2..]);
    let channel = parser.parse_expr()?;
    parser.expect_sym(',')?;
    let value = parser.parse_expr()?;
    Ok(Stmt::PutHash {
        channel: Box::new(channel),
        value: Box::new(value),
    })
}

fn parse_input(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(tokens);
    let hash = parser.accept_sym('#');
    let channel = if hash {
        let channel = parser.parse_expr()?;
        parser.accept_sym(',');
        Some(channel)
    } else {
        None
    };
    let mut names: Vec<(Option<String>, String, Vec<Expr>)> = Vec::new();
    let mut prompt = String::new();
    let mut has_prompt = false;
    while !parser.eof() {
        if let Some(Token::Str(s)) = parser.peek() {
            prompt.push_str(s);
            has_prompt = true;
            parser.pos += 1;
            parser.accept_sym(';');
            continue;
        }
        if parser.accept_sym(',') || parser.accept_sym(';') {
            continue;
        }
        let name = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        let mut indices = Vec::new();
        if parser.accept_sym('(') {
            loop {
                indices.push(parser.parse_expr()?);
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
        names.push((
            if has_prompt {
                Some(core::mem::take(&mut prompt))
            } else {
                None
            },
            name,
            indices,
        ));
        has_prompt = false;
        if !parser.accept_sym(',') && !parser.accept_sym(';') {
            break;
        }
    }
    if names.is_empty() {
        return Err(BasicError::new("Mistake"));
    }
    if let Some(channel) = channel {
        Ok(Stmt::InputHash {
            channel,
            names: names
                .into_iter()
                .map(|(_, name, indices)| (name, indices))
                .collect(),
        })
    } else {
        Ok(Stmt::Input(names))
    }
}

fn parse_mid_assign(tokens: &[Token]) -> Result<Stmt> {
    let mut parser = Parser::new(&tokens[1..]);
    parser.expect_sym('(')?;
    let target_name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    let target = if parser.accept_sym('(') {
        let mut indices = Vec::new();
        if !parser.accept_sym(')') {
            loop {
                indices.push(parser.parse_expr()?);
                if parser.accept_sym(',') {
                    continue;
                }
                parser.expect_sym(')')?;
                break;
            }
        }
        Expr::Call(target_name, indices)
    } else {
        Expr::Var(target_name)
    };
    parser.expect_sym(',')?;
    let start = parser.parse_expr()?;
    let len = if parser.accept_sym(',') {
        Some(Box::new(parser.parse_expr()?))
    } else {
        None
    };
    parser.expect_sym(')')?;
    parser.expect_sym('=')?;
    let value = parser.parse_expr()?;
    Ok(Stmt::MidAssign {
        target: Box::new(target),
        start: Box::new(start),
        len,
        value: Box::new(value),
    })
}

fn parse_assignment(tokens: &[Token]) -> Result<Stmt> {
    if tokens
        .first()
        .and_then(|t| t.ident())
        .is_some_and(|n| n.eq_ignore_ascii_case("MID$"))
        && tokens.get(1).is_some_and(|t| t.is_sym('('))
    {
        return parse_mid_assign(tokens);
    }
    if tokens
        .first()
        .is_some_and(|t| t.is_sym('?') || t.is_sym('!') || t.is_sym('$'))
    {
        let mut parser = Parser::new(tokens);
        let width = if parser.accept_sym('?') {
            1
        } else if parser.accept_sym('!') {
            4
        } else {
            parser.accept_sym('$');
            0
        };
        let addr = parser.parse_atom()?;
        parser.expect_sym('=')?;
        let value = parser.parse_expr()?;
        return Ok(Stmt::Poke { width, addr, value });
    }
    let mut parser = Parser::new(tokens);
    let name = parser
        .next_ident()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .to_ascii_uppercase();
    // Object member assignment: obj.member = expr
    if parser.accept_sym('.') {
        let member = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        parser.expect_sym('=')?;
        let value = parser.parse_expr()?;
        return Ok(Stmt::MemberAssign {
            base: name,
            member,
            value: Box::new(value),
        });
    }
    let mut indices = Vec::new();
    if parser.accept_sym('(') {
        loop {
            indices.push(parser.parse_expr()?);
            if parser.accept_sym(',') {
                continue;
            }
            parser.expect_sym(')')?;
            break;
        }
    }
    if parser.accept_sym('.') && !indices.is_empty() {
        let member = parser
            .next_ident()
            .ok_or_else(|| BasicError::new("Mistake"))?
            .to_ascii_uppercase();
        parser.expect_sym('=')?;
        let value = parser.parse_expr()?;
        return Ok(Stmt::ArrayMemberAssign {
            name,
            indices,
            member,
            value: Box::new(value),
        });
    }
    if parser.accept_sym('=') {
        let value = parser.parse_expr()?;
        return Ok(Stmt::Assign {
            name,
            indices,
            value,
        });
    }
    if parser.eof() {
        // Bare call statement: NAME(args) or NAME with nothing after
        // it is a PROC call (or an unqualified method call inside a
        // class body, resolved at run time).
        let ret_args = vec![None; indices.len()];
        return Ok(Stmt::ProcCall {
            name,
            args: indices,
            ret_args,
        });
    }
    Err(BasicError::new("Mistake"))
}

fn parse_line_number_expr(tokens: &[Token]) -> Result<u32> {
    let mut parser = Parser::new(tokens);
    let value = parser.parse_expr()?;
    match value {
        Expr::Number(n) if n >= 0.0 => Ok(n as u32),
        _ => Err(BasicError::new("Mistake")),
    }
}

fn parse_all_expr(tokens: &[Token]) -> Result<Expr> {
    let mut parser = Parser::new(tokens);
    let expr = parser.parse_expr()?;
    if !parser.eof() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(expr)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn tokens_at(&self) -> &'a [Token] {
        &self.tokens[self.pos..]
    }

    fn next_ident(&mut self) -> Option<&'a str> {
        let token = self.tokens.get(self.pos)?;
        if let Token::Ident(name) = token {
            self.pos += 1;
            Some(name)
        } else {
            None
        }
    }

    fn accept_sym(&mut self, ch: char) -> bool {
        if self.peek().is_some_and(|t| t.is_sym(ch)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, ch: char) -> Result<()> {
        if self.accept_sym(ch) {
            Ok(())
        } else {
            Err(BasicError::new("Mistake"))
        }
    }

    fn accept_word(&mut self, word: &str) -> bool {
        if self.peek().is_some_and(|t| t.is_ident(word)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_word(&mut self, word: &str) -> Result<()> {
        if self.accept_word(word) {
            Ok(())
        } else {
            Err(BasicError::new("Mistake"))
        }
    }

    fn parse_expr(&mut self) -> Result<Expr> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr> {
        let mut expr = self.parse_and()?;
        while self.accept_word("OR") {
            let rhs = self.parse_and()?;
            expr = Expr::Binary(BinOp::Or, Box::new(expr), Box::new(rhs));
        }
        Ok(expr)
    }

    fn parse_and(&mut self) -> Result<Expr> {
        let mut expr = self.parse_not()?;
        while self.accept_word("AND") {
            let rhs = self.parse_not()?;
            expr = Expr::Binary(BinOp::And, Box::new(expr), Box::new(rhs));
        }
        Ok(expr)
    }

    fn parse_not(&mut self) -> Result<Expr> {
        if self.accept_word("NOT") {
            Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_not()?)))
        } else {
            self.parse_compare()
        }
    }

    fn parse_compare(&mut self) -> Result<Expr> {
        let mut expr = self.parse_add()?;
        loop {
            if self.accept_word("IS") {
                let negate = self.accept_word("NOT");
                let rhs = self.parse_add()?;
                expr = Expr::Binary(
                    if negate { BinOp::IsNot } else { BinOp::Is },
                    Box::new(expr),
                    Box::new(rhs),
                );
                continue;
            }
            let op = match self.peek() {
                Some(Token::Sym('=')) => Some(BinOp::Eq),
                Some(Token::Op(s)) if s == "<>" => Some(BinOp::Ne),
                Some(Token::Sym('<')) => Some(BinOp::Lt),
                Some(Token::Op(s)) if s == "<=" => Some(BinOp::Le),
                Some(Token::Sym('>')) => Some(BinOp::Gt),
                Some(Token::Op(s)) if s == ">=" => Some(BinOp::Ge),
                _ => None,
            };
            let Some(op) = op else { break };
            self.pos += 1;
            let rhs = self.parse_add()?;
            expr = Expr::Binary(op, Box::new(expr), Box::new(rhs));
        }
        Ok(expr)
    }

    fn parse_add(&mut self) -> Result<Expr> {
        let mut expr = self.parse_mul()?;
        loop {
            if self.accept_sym('+') {
                let rhs = self.parse_mul()?;
                expr = Expr::Binary(BinOp::Add, Box::new(expr), Box::new(rhs));
            } else if self.accept_sym('-') {
                let rhs = self.parse_mul()?;
                expr = Expr::Binary(BinOp::Sub, Box::new(expr), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_mul(&mut self) -> Result<Expr> {
        let mut expr = self.parse_pow()?;
        loop {
            let op = if self.accept_sym('*') {
                Some(BinOp::Mul)
            } else if self.accept_sym('/') {
                Some(BinOp::Div)
            } else if self.accept_word("MOD") {
                Some(BinOp::Mod)
            } else if self.accept_word("DIV") {
                Some(BinOp::IDiv)
            } else {
                None
            };
            let Some(op) = op else { break };
            let rhs = self.parse_pow()?;
            expr = Expr::Binary(op, Box::new(expr), Box::new(rhs));
        }
        Ok(expr)
    }

    fn parse_pow(&mut self) -> Result<Expr> {
        let expr = self.parse_unary()?;
        if self.accept_sym('^') {
            let rhs = self.parse_pow()?;
            Ok(Expr::Binary(BinOp::Pow, Box::new(expr), Box::new(rhs)))
        } else {
            Ok(expr)
        }
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        if self.accept_sym('-') {
            Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)))
        } else if self.accept_sym('+') {
            self.parse_unary()
        } else {
            self.parse_atom()
        }
    }

    fn parse_atom(&mut self) -> Result<Expr> {
        let Some(token) = self.tokens.get(self.pos) else {
            return Err(BasicError::new("Mistake"));
        };
        if token.is_sym('?') || token.is_sym('!') || token.is_sym('$') {
            let width = if token.is_sym('?') {
                1
            } else if token.is_sym('!') {
                4
            } else {
                0
            };
            self.pos += 1;
            let addr = self.parse_atom()?;
            return Ok(Expr::Peek {
                width,
                addr: Box::new(addr),
            });
        }
        let expr = match token {
            Token::Number(n) => {
                self.pos += 1;
                Expr::Number(*n)
            }
            Token::Str(s) => {
                self.pos += 1;
                Expr::Str(s.clone())
            }
            Token::Ident(name) => {
                self.pos += 1;
                let mut upper = name.to_ascii_uppercase();
                if matches!(upper.as_str(), "EOF" | "PTR" | "BGET" | "EXT")
                    && self.peek().is_some_and(|t| t.is_sym('#'))
                {
                    self.pos += 1;
                    let channel = self.parse_atom()?;
                    return Ok(Expr::Call(format!("{upper}#"), vec![channel]));
                }
                if upper == "FN" {
                    let next = self
                        .next_ident()
                        .ok_or_else(|| BasicError::new("Mistake"))?
                        .to_ascii_uppercase();
                    upper = format!("FN{}", next);
                }
                if upper == "NEW" {
                    let class = if self.accept_sym('(') {
                        let class = parse_dotted_name(self)?;
                        let mut args = Vec::new();
                        while self.accept_sym(',') {
                            args.push(self.parse_expr()?);
                        }
                        self.expect_sym(')')?;
                        return Ok(Expr::New { class, args });
                    } else {
                        parse_dotted_name(self)?
                    };
                    return Ok(Expr::New {
                        class,
                        args: Vec::new(),
                    });
                }
                while self.accept_sym('.') {
                    let member = self
                        .next_ident()
                        .ok_or_else(|| BasicError::new("Mistake"))?
                        .to_ascii_uppercase();
                    upper = format!("{}.{}", upper, member);
                }
                // Bare character-input builtins need no parentheses.
                if matches!(
                    upper.as_str(),
                    "GET$"
                        | "GET"
                        | "INKEY$"
                        | "POS"
                        | "VPOS"
                        | "MOUSE"
                        | "MOUSEX"
                        | "MOUSEY"
                        | "BUTTON"
                ) && !self.peek().is_some_and(|t| t.is_sym('('))
                {
                    return Ok(Expr::Call(upper, Vec::new()));
                }
                if self.accept_sym('(') {
                    let mut args = Vec::new();
                    if !self.accept_sym(')') {
                        loop {
                            args.push(self.parse_expr()?);
                            if self.accept_sym(',') {
                                continue;
                            }
                            self.expect_sym(')')?;
                            break;
                        }
                    }
                    Expr::Call(upper, args)
                } else if upper.starts_with("FN") && upper.len() > 2 && !upper.contains('.') {
                    // FNname with no parameter list is a zero-argument
                    // call (BBC idiom: PRINT FNpop, X=FNa+1), matching
                    // the Python reference's FN-prefix rule.
                    Expr::Call(upper, Vec::new())
                } else {
                    Expr::Var(upper)
                }
            }
            Token::Sym('(') => {
                self.pos += 1;
                let expr = self.parse_expr()?;
                self.expect_sym(')')?;
                expr
            }
            _ => return Err(BasicError::new("Mistake")),
        };
        // Postfix member access/call on call results, e.g.
        // `P(0).name$` and `P(0).method(args)`.
        let mut expr = expr;
        while matches!(
            expr,
            Expr::Call(..) | Expr::MemberAccess { .. } | Expr::MemberCall { .. }
        ) && self.accept_sym('.')
        {
            let member = self
                .next_ident()
                .ok_or_else(|| BasicError::new("Mistake"))?
                .to_ascii_uppercase();
            if self.accept_sym('(') {
                let mut args = Vec::new();
                if !self.accept_sym(')') {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.accept_sym(',') {
                            continue;
                        }
                        self.expect_sym(')')?;
                        break;
                    }
                }
                expr = Expr::MemberCall {
                    base: Box::new(expr),
                    member,
                    args,
                };
            } else {
                expr = Expr::MemberAccess {
                    base: Box::new(expr),
                    member,
                };
            }
        }
        Ok(expr)
    }
}

pub fn parse_expression(source: &str) -> Result<Expr> {
    let tokens = lex_line(source)?;
    let mut parser = Parser::new(&tokens);
    let expr = parser.parse_expr()?;
    if !parser.eof() {
        return Err(BasicError::new("Mistake"));
    }
    Ok(expr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_numbers_and_colons() {
        let program = parse_program("10 A=1:B=2\n20 PRINT A+B\n").unwrap();
        assert_eq!(program.lines.len(), 2);
        assert_eq!(program.lines[0].number, 10);
        assert_eq!(program.lines[0].statements.len(), 2);
    }

    #[test]
    fn parse_if_then_else() {
        let program = parse_program("10 IF 1=1 THEN PRINT \"yes\" ELSE PRINT \"no\"\n").unwrap();
        let Stmt::If {
            then_body,
            else_body,
            ..
        } = &program.lines[0].statements[0]
        else {
            panic!("not IF");
        };
        assert_eq!(then_body.len(), 1);
        assert_eq!(else_body.len(), 1);
    }
}
