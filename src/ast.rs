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
    Next(Vec<String>),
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
    /// BBC-style `DIM name size`: reserve `size` bytes in the code
    /// arena and bind `name` to the reserved address.
    DimBytes(Vec<(String, Expr)>),
    /// Console INPUT items: (prompt printed before the variable,
    /// variable name, array indices if any).
    Input(Vec<(Option<String>, String, Vec<Expr>)>),
    InputHash {
        channel: Expr,
        names: Vec<(String, Vec<Expr>)>,
    },
    CloseHash(Expr),
    /// Host hardware bridge call as a statement: `HW handle, "cmd", ...`
    /// (expression form `HW(...)` is an ordinary call). The Rust port
    /// has no hardware backend yet: arguments are evaluated for their
    /// effects/errors and the result discarded (expression form
    /// returns 0).
    HwCall(Vec<Expr>),
    /// `BPUT#channel,byte[,byte...]`
    BputHash {
        channel: Box<Expr>,
        bytes: Vec<Expr>,
    },
    /// `GET#channel, var$` - read one record (until CR/LF/EOF).
    GetHash {
        channel: Box<Expr>,
        name: String,
        indices: Vec<Expr>,
    },
    /// `PUT#channel, string` - write raw string bytes.
    PutHash {
        channel: Box<Expr>,
        value: Box<Expr>,
    },
    /// `PTR#channel = pos`
    PtrHashAssign {
        channel: Box<Expr>,
        value: Box<Expr>,
    },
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
        /// Statements written on the DEF line itself (after the
        /// parameter list), executed before following body lines.
        body: Vec<Stmt>,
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
    /// `ON expr GOTO/GOSUB target,...` (1-based selection;
    /// out-of-range falls through).
    OnDispatch {
        index: Box<Expr>,
        gosub: bool,
        targets: Vec<Expr>,
    },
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
