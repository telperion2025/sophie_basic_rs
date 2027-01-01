// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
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
    /// Object construction: `NEW(ClassName[, args...])`; the class
    /// name may be dotted for nested classes (`NEW(Outer.Inner)`).
    New {
        class: String,
        args: Vec<Expr>,
    },
    /// Postfix member read on a computed base (`P(0).name$`).
    MemberAccess {
        base: Box<Expr>,
        member: String,
    },
    /// Postfix method call on a computed base (`P(0).method(args)`).
    MemberCall {
        base: Box<Expr>,
        member: String,
        args: Vec<Expr>,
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
    /// Identity comparison (`x IS y` / `x IS NOT y`): object identity
    /// for objects (NOTHING above all), value equality otherwise.
    Is,
    IsNot,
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
    /// `MID$(target,start[,len]) = value` substring assignment.
    /// The target never changes length (BBC rule; see runtime).
    MidAssign {
        target: Box<Expr>,
        start: Box<Expr>,
        len: Option<Box<Expr>>,
        value: Box<Expr>,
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
    /// `RANDOMIZE [seed]` - reseed the RND generator.
    Randomize(Option<Expr>),
    /// `HWCLOSE handle` - close a hardware bridge handle.
    HwClose(Expr),
    /// `VDU codes...` - VDU code sequence (hosted subset).
    Vdu(Vec<Expr>),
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
    // ---- OOP: class definitions (scanned at runtime, bodies run
    // only as methods). Nested CLASS lines nest by name prefix.
    Class {
        name: String,
        parent: Option<String>,
        implements: Vec<String>,
    },
    EndClass,
    /// `PUBLIC a,b` / field declarations inside a CLASS body.
    ClassField {
        private: bool,
        names: Vec<String>,
    },
    /// `SUB name(params)` / `FUNCTION name(params)` inside CLASS.
    MethodStart {
        name: String,
        params: Vec<String>,
        is_fn: bool,
    },
    MethodEnd,
    /// `PROPERTY name[(params)]` inside CLASS.
    PropertyStart {
        name: String,
        params: Vec<String>,
    },
    PropGet,
    PropSet {
        params: Vec<String>,
    },
    /// `ENDGET` / `ENDSET`.
    PropSectionEnd,
    EndProperty,
    /// `obj.member = expr` (also `ME.`/`SUPER.` prefixes).
    MemberAssign {
        base: String,
        member: String,
        value: Box<Expr>,
    },
    /// `arr(idx).member = value`: member assignment on an object
    /// stored in an array element.
    ArrayMemberAssign {
        name: String,
        indices: Vec<Expr>,
        member: String,
        value: Box<Expr>,
    },
    /// `WITH obj` ... `ENDWITH`: unqualified names resolve to fields
    /// (then properties/methods) of the object.
    With(Expr),
    EndWith,
    // ---- Events
    RaiseEvent {
        id: Expr,
        data: Option<Box<Expr>>,
    },
    Wait,
    OnEvent {
        id: Expr,
        handler: EventHandler,
    },
    // ---- Graphics (hosted screen model)
    Mode(Expr),
    Clg,
    /// `CHAIN "file"`: end this program, then load and run another,
    /// keeping the resident integers A%-Z% (and @%).
    Chain(Expr),
    /// Text-screen and display statements that take a plain list of
    /// expressions: CLS, COLOUR, TINT, SOUND, ENVELOPE, VOICE,
    /// FRAMEBEGIN, FRAMEEND, LINE (graphics), WIDTH.
    Screen(ScreenOp, Vec<Expr>),
    Gcol {
        /// Set when the two-argument `GCOL mode,colour` form is used.
        mode: Option<Box<Expr>>,
        colour: Expr,
    },
    Move {
        x: Expr,
        y: Expr,
    },
    Draw {
        x: Expr,
        y: Expr,
    },
    Plot {
        k: Expr,
        x: Expr,
        y: Expr,
    },
    Fill {
        x: Expr,
        y: Expr,
    },
    Circle {
        x: Expr,
        y: Expr,
        r: Expr,
    },
    Ellipse {
        x: Expr,
        y: Expr,
        a: Expr,
        b: Expr,
    },
    Rectangle {
        x: Expr,
        y: Expr,
        w: Expr,
        h: Expr,
        filled: Option<Box<Expr>>,
    },
    Origin {
        x: Expr,
        y: Expr,
    },
    Nop,
}

/// The statements carried by [`Stmt::Screen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenOp {
    /// `CLS`: clear the text screen.
    Cls,
    /// `COLOUR n` / `COLOR n`: text colour (128+n: background).
    Colour,
    /// `TINT n,r,g,b`: recorded only, as in the Python reference.
    Tint,
    /// `SOUND ch,amp,pitch,dur`: accepted, silent (the reference's default).
    Sound,
    /// `ENVELOPE ...` / `VOICE ...`: parameters accepted and ignored.
    Envelope,
    /// `FRAMEBEGIN` / `FRAMEEND`: hold display updates, then show them at once.
    FrameBegin,
    FrameEnd,
    /// `LINE x1,y1,x2,y2`: a graphics line.
    Line,
    /// `WIDTH n`: start a new line after n characters (0: no limit).
    Width,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventHandler {
    Proc {
        name: String,
        params: Vec<String>,
    },
    Gosub(u32),
    Goto(u32),
    /// `ON EVENT id obj.method[(data)]` - instance method binding.
    Method {
        obj: String,
        member: String,
        wants_data: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaseTest {
    Value(Expr),
    Range(Expr, Expr),
    Compare(BinOp, Expr),
}
