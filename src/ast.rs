#[cfg(not(feature = "std"))]
use alloc::{boxed::Box, string::String, vec::Vec};

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Str(String),
    Var(String),
    Call(String, Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// Memory peek: width 1 (`?`) or 4 (`!`), little-endian.
    Peek {
        width: u8,
        addr: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    IDiv,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PrintSep {
    None,
    Semicolon,
    Comma,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintItem {
    pub expr: Expr,
    pub sep: PrintSep,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Print {
        items: Vec<PrintItem>,
        newline: bool,
    },
    PrintHash {
        channel: Expr,
        items: Vec<PrintItem>,
        newline: bool,
    },
    Assign {
        name: String,
        indices: Vec<Expr>,
        value: Expr,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    IfBlock {
        cond: Expr,
    },
    Else,
    /// `ELSE IF ...` line: an else branch whose first statement is a
    /// nested IF (block or inline) sharing the outer ENDIF.
    ElseWithIf(Box<Stmt>),
    EndIf,
    Exit(String),
    For {
        var: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
    },
    Next(Option<String>),
    While(Expr),
    EndWhile,
    Repeat,
    Until(Expr),
    Goto(u32),
    Gosub(u32),
    Return,
    End,
    Stop,
    Dim(Vec<(String, Vec<Expr>)>),
    Input(Vec<String>),
    InputHash {
        channel: Expr,
        names: Vec<String>,
    },
    CloseHash(Expr),
    /// Host hardware bridge call as a statement: `HW handle, "cmd", ...`
    /// (expression form `HW(...)` is an ordinary call). The Rust port
    /// has no hardware backend yet: arguments are evaluated for their
    /// effects/errors and the result discarded (expression form
    /// returns 0).
    HwCall(Vec<Expr>),
    LineInput {
        channel: Option<Box<Expr>>,
        targets: Vec<(String, Vec<Expr>)>,
    },
    Def {
        name: String,
        params: Vec<String>,
        ret_params: Vec<String>,
        is_fn: bool,
        inline: Option<Expr>,
    },
    EndDef,
    ProcCall {
        name: String,
        args: Vec<Expr>,
        ret_args: Vec<Option<String>>,
    },
    ReturnValue(Expr),
    Data(Vec<Expr>),
    Read(Vec<String>),
    Restore(Option<Expr>),
    Library(String),
    Use {
        path: String,
        alias: String,
    },
    Swap(String, String),
    SwapArray {
        left_name: String,
        left_indices: Vec<Expr>,
        right_name: String,
        right_indices: Vec<Expr>,
    },
    Local(Vec<String>),
    Private(Vec<String>),
    OnError {
        handler: Vec<Stmt>,
        local: bool,
    },
    OnErrorOff,
    RestoreError,
    Error {
        code: Option<Expr>,
        message: Expr,
    },
    Case(Expr),
    Cpu(Option<String>),
    Call(Expr),
    Asm {
        addr: Option<Expr>,
        lines: Vec<String>,
    },
    Poke {
        width: u8,
        addr: Expr,
        value: Expr,
    },
    When {
        tests: Vec<CaseTest>,
        body: Vec<Stmt>,
    },
    Otherwise {
        body: Vec<Stmt>,
    },
    EndCase,
    Nop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaseTest {
    Value(Expr),
    Range(Expr, Expr),
    Compare(BinOp, Expr),
}
