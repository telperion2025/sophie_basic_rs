use std::collections::HashMap;

use crate::ast::{BinOp, CaseTest, Expr, PrintItem, PrintSep, Stmt, UnOp};
use crate::error::{BasicError, Result};
use crate::parser::{parse_expression, parse_program, Program};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmMode {
    Arm32,
    Arm64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emitted {
    pub mode: ArmMode,
    pub bytes: Vec<u8>,
    pub asm: Vec<String>,
}

impl Emitted {
    pub fn hex(&self) -> String {
        self.bytes
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect::<String>()
    }
}

pub fn compile_numeric(expr: &Expr, mode: ArmMode) -> Result<Emitted> {
    let mut c = Compiler {
        mode,
        bytes: Vec::new(),
        asm: Vec::new(),
        slots: HashMap::new(),
        labels: HashMap::new(),
        next_label: 0,
        fixups: Vec::new(),
        functions: HashMap::new(),
        procedures: HashMap::new(),
        private_slots: HashMap::new(),
        private_str_slots: HashMap::new(),
        allocated_string_fns: std::collections::HashSet::new(),
        return_label: None,
        temp_base: 0,
        temp_cursor: 0,
        arrays: HashMap::new(),
        next_slot: 0,
        data: Vec::new(),
        data_fixups: Vec::new(),
        str_slots: HashMap::new(),
        data_table_offset: None,
        data_count: 0,
        data_pos_offset: 0,
        line_labels: HashMap::new(),
        done_label: None,
        gosub_stack_offset: None,
        gosub_sp_offset: 0,
        global_num_slots: HashMap::new(),
        global_str_slots: HashMap::new(),
        output_fd_offset: None,
        channel_table_offset: None,
        channel_next_offset: 0,
        error_state_offset: None,
        error_handler: None,
        error_handler_prev: None,
        asm_cave_offset: None,
        data_addr_fixups: Vec::new(),
        current_line: 0,
        rng_state_offset: None,
        baremetal: false,
        string_arena_offset: None,
        string_arena_cur_offset: 0,
    };
    c.emit_expr(expr, 0)?;
    match mode {
        ArmMode::Arm64 => c.emit_word(0xD65F_03C0, "ret"),
        ArmMode::Arm32 => c.emit_word(0xE12F_FF1E, "bx lr"),
    }
    Ok(Emitted {
        mode,
        bytes: c.bytes,
        asm: c.asm,
    })
}

#[derive(Debug, Clone, Copy)]
enum FixupKind {
    B,
    Cbz,
    Cbnz,
    Cond(u32),
    Bl,
    AdrLabel,
}

#[derive(Debug, Clone, Copy)]
struct ArraySlot {
    base: usize, // frame slot of first element (when data_offset is None)
    stride: usize,
    len: usize, // total reserved scalar slots per element-set; used for whole-array SWAP
    data_offset: Option<usize>, // .data byte offset for shared top-level arrays
}

#[derive(Debug, Clone, Copy)]
struct Fixup {
    at: usize,
    label: usize,
    kind: FixupKind,
    reg: u32,
}

struct Compiler {
    mode: ArmMode,
    bytes: Vec<u8>,
    asm: Vec<String>,
    slots: HashMap<String, usize>,
    labels: HashMap<usize, usize>,
    next_label: usize,
    fixups: Vec<Fixup>,
    functions: HashMap<String, usize>,
    procedures: HashMap<String, usize>,
    private_slots: HashMap<String, usize>, // procedure-local persistent numeric storage in .data
    private_str_slots: HashMap<String, usize>, // procedure-local persistent string ptr+len in .data
    allocated_string_fns: std::collections::HashSet<String>,
    return_label: Option<usize>,
    temp_base: usize,
    temp_cursor: usize,
    arrays: HashMap<String, ArraySlot>,
    next_slot: usize,
    data: Vec<u8>,
    data_fixups: Vec<(usize, usize, u32)>,
    str_slots: HashMap<String, usize>, // base slot: ptr at base, len at base+1
    data_table_offset: Option<usize>,  // DATA table base offset in .data
    data_count: usize,                 // number of DATA entries
    data_pos_offset: usize,            // .data offset of shared DATA position cell
    line_labels: HashMap<u32, usize>,  // BASIC line number -> code label (per compilation unit)
    done_label: Option<usize>,         // main-program epilogue label for END/STOP
    gosub_stack_offset: Option<usize>, // .data offset of GOSUB return-address stack
    gosub_sp_offset: usize,            // .data offset of GOSUB stack depth cell
    global_num_slots: HashMap<String, usize>, // shared top-level numeric scalars in .data
    global_str_slots: HashMap<String, usize>, // shared top-level string ptr+len in .data
    output_fd_offset: Option<usize>,   // .data cell: PRINT# target fd (0 = stdout)
    channel_table_offset: Option<usize>, // .data channel table (fd,kind) x16
    channel_next_offset: usize,        // .data offset of next BASIC channel id cell
    error_state_offset: Option<usize>, // .data: ERR, ERL, REPORT$ ptr/len, active flag
    error_handler: Option<Vec<Stmt>>,  // compile-time ON ERROR handler statements
    error_handler_prev: Option<Vec<Stmt>>, // previous handler for RESTORE ERROR
    asm_cave_offset: Option<usize>,    // .data offset of the ASM (P%) cave
    data_addr_fixups: Vec<(usize, usize)>, // (slot data offset, target data offset)
    current_line: u32,                 // line being compiled (for ERL)
    rng_state_offset: Option<usize>,   // .data offset of the 64-bit RND state
    baremetal: bool,                   // emit UART/semihosting instead of Linux syscalls
    string_arena_offset: Option<usize>, // .data baremetal string arena base
    string_arena_cur_offset: usize,    // .data offset of arena bump cursor cell
}

impl Compiler {
    fn emit_word(&mut self, word: u32, text: impl Into<String>) {
        self.bytes.extend_from_slice(&word.to_le_bytes());
        self.asm.push(text.into());
    }

    fn emit_expr(&mut self, expr: &Expr, reg: u32) -> Result<()> {
        if reg >= 8 {
            return Err(BasicError::new("ARM compiler: expression too deep"));
        }
        match expr {
            Expr::Number(n) => {
                if n.fract() != 0.0 {
                    return Err(BasicError::new(
                        "ARM compiler: only integer numeric literals",
                    ));
                }
                self.emit_imm(reg, *n as i64)?;
            }
            Expr::Unary(UnOp::Neg, inner) => {
                if let Expr::Number(n) = inner.as_ref() {
                    if n.fract() == 0.0 {
                        match self.mode {
                            ArmMode::Arm32 if *n == 2_147_483_648.0 => {
                                self.emit_imm(reg, i32::MIN as i64)?;
                                return Ok(());
                            }
                            ArmMode::Arm64 if *n == 9_223_372_036_854_775_808.0 => {
                                self.emit_imm(reg, i64::MIN)?;
                                return Ok(());
                            }
                            _ => {}
                        }
                    }
                }
                self.emit_expr(inner, reg)?;
                match self.mode {
                    ArmMode::Arm64 => {
                        let word = 0xCB00_0000 | (reg << 16) | (0x1F << 5) | reg;
                        self.emit_word(word, format!("neg x{}, x{}", reg, reg));
                    }
                    ArmMode::Arm32 => {
                        let word = 0xE260_0000 | (reg << 16) | (reg << 12);
                        self.emit_word(word, format!("rsb r{}, r{}, #0", reg, reg));
                    }
                }
            }
            Expr::Unary(UnOp::Not, inner) => {
                self.emit_expr(inner, reg)?;
                let is_false = self.new_label();
                let done = self.new_label();
                self.emit_cmp_imm(reg, 0);
                self.emit_bcond_label(0, is_false); // eq => value was falsey, NOT gives -1
                self.emit_imm(reg, 0)?;
                self.emit_branch(done);
                self.place_label(is_false);
                self.emit_imm(reg, -1)?;
                self.place_label(done);
            }
            Expr::Binary(op, left, right) if matches!(op, BinOp::And | BinOp::Or) => {
                if reg != 0 {
                    return Err(BasicError::new(
                        "ARM compiler: AND/OR requires result register 0",
                    ));
                }
                let false_label = self.new_label();
                let done = self.new_label();
                self.emit_expr(left, 0)?;
                if *op == BinOp::And {
                    self.emit_cbz(0, false_label, false); // jump to false when left is 0
                    self.emit_expr(right, 0)?;
                    self.emit_cbz(0, false_label, false);
                    self.emit_imm(0, -1)?;
                    self.emit_branch(done);
                    self.place_label(false_label);
                    self.emit_imm(0, 0)?;
                    self.place_label(done);
                } else {
                    let true_label = self.new_label();
                    self.emit_cbz(0, true_label, true); // jump to true when left is nonzero
                    self.emit_expr(right, 0)?;
                    self.emit_cbz(0, false_label, false);
                    self.place_label(true_label);
                    self.emit_imm(0, -1)?;
                    self.emit_branch(done);
                    self.place_label(false_label);
                    self.emit_imm(0, 0)?;
                    self.place_label(done);
                }
                return Ok(());
            }
            Expr::Binary(op, left, right)
                if matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                ) =>
            {
                if reg != 0 {
                    return Err(BasicError::new(
                        "ARM compiler: comparison requires result register 0",
                    ));
                }
                let true_label = self.new_label();
                let done = self.new_label();
                self.emit_compare_branch(*op, left, right, true_label, true)?;
                self.emit_imm(reg, 0)?; // false
                self.emit_branch(done);
                self.place_label(true_label);
                self.emit_imm(reg, -1)?; // true
                self.place_label(done);
                return Ok(());
            }
            Expr::Binary(op, left, right) => {
                let needs_temp = contains_call(left)
                    || contains_call(right)
                    || matches!(op, BinOp::Mod | BinOp::IDiv | BinOp::Pow);
                if needs_temp {
                    if reg != 0 {
                        return Err(BasicError::new(
                            "ARM compiler: complex expression requires result register 0",
                        ));
                    }
                    let base = self.temp_cursor;
                    let left_slot = self.temp_base + base;
                    let right_slot = self.temp_base + base + 1;
                    self.temp_cursor += 2;
                    self.emit_expr(left, 0)?;
                    self.emit_store(0, left_slot)?;
                    self.emit_expr(right, 1)?;
                    self.emit_store(1, right_slot)?;
                    self.emit_load(0, left_slot)?;
                    self.emit_load(1, right_slot)?;
                    if *op == BinOp::Pow {
                        self.emit_pow()?;
                    } else {
                        self.emit_binop(*op, 0, 1)?;
                    }
                    self.temp_cursor = base;
                    return Ok(());
                }
                self.emit_expr(left, reg)?;
                self.emit_expr(right, reg + 1)?;
                match (self.mode, op) {
                    (ArmMode::Arm64, BinOp::Add) => {
                        let word = 0x8B00_0000 | ((reg + 1) << 16) | (reg << 5) | reg;
                        self.emit_word(word, format!("add x{}, x{}, x{}", reg, reg, reg + 1));
                    }
                    (ArmMode::Arm64, BinOp::Sub) => {
                        let word = 0xCB00_0000 | ((reg + 1) << 16) | (reg << 5) | reg;
                        self.emit_word(word, format!("sub x{}, x{}, x{}", reg, reg, reg + 1));
                    }
                    (ArmMode::Arm64, BinOp::Mul) => {
                        let word =
                            0x9B00_0000 | ((reg + 1) << 16) | (0x1F << 10) | (reg << 5) | reg;
                        self.emit_word(word, format!("mul x{}, x{}, x{}", reg, reg, reg + 1));
                    }
                    (ArmMode::Arm32, BinOp::Add) => {
                        let word = 0xE080_0000 | (reg << 16) | (reg << 12) | (reg + 1);
                        self.emit_word(word, format!("add r{}, r{}, r{}", reg, reg, reg + 1));
                    }
                    (ArmMode::Arm32, BinOp::Sub) => {
                        let word = 0xE040_0000 | (reg << 16) | (reg << 12) | (reg + 1);
                        self.emit_word(word, format!("sub r{}, r{}, r{}", reg, reg, reg + 1));
                    }
                    (ArmMode::Arm32, BinOp::Mul) => {
                        let word = 0xE000_0090 | (reg << 16) | ((reg + 1) << 8) | reg;
                        self.emit_word(word, format!("mul r{}, r{}, r{}", reg, reg, reg + 1));
                    }
                    _ => {
                        return Err(BasicError::new(format!(
                            "ARM compiler: operator {:?} is not native yet",
                            op
                        )))
                    }
                }
            }
            Expr::Call(name, args) => {
                let upper = name.to_ascii_uppercase();
                if upper == "ABS" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: ABS takes 1 arg"));
                    }
                    self.emit_expr(&args[0], reg)?;
                    let done = self.new_label();
                    self.emit_cmp_imm(reg, 0);
                    self.emit_bcond_label(0xA, done); // ge
                    match self.mode {
                        ArmMode::Arm64 => self.emit_word(
                            0xCB00_03E0 | (reg << 16) | reg,
                            format!("neg x{}, x{}", reg, reg),
                        ),
                        ArmMode::Arm32 => self.emit_word(
                            0xE260_0000 | (reg << 16) | (reg << 12),
                            format!("rsb r{}, r{}, #0", reg, reg),
                        ),
                    }
                    self.place_label(done);
                    return Ok(());
                }
                if upper == "SGN" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: SGN takes 1 arg"));
                    }
                    self.emit_expr(&args[0], reg)?;
                    let neg = self.new_label();
                    let done = self.new_label();
                    let nonzero = self.new_label();
                    self.emit_cmp_imm(reg, 0);
                    self.emit_bcond_label(1, nonzero); // ne
                    self.emit_imm(reg, 0)?;
                    self.emit_branch(done);
                    self.place_label(nonzero);
                    self.emit_cmp_imm(reg, 0);
                    self.emit_bcond_label(0xB, neg); // lt
                    self.emit_imm(reg, 1)?;
                    self.emit_branch(done);
                    self.place_label(neg);
                    self.emit_imm(reg, -1)?;
                    self.place_label(done);
                    return Ok(());
                }
                if upper == "OPENIN" || upper == "OPENOUT" || upper == "OPENUP" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: OPEN takes 1 arg"));
                    }
                    self.emit_open(&upper, &args[0], reg)?;
                    return Ok(());
                }
                if upper == "INT" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: INT takes 1 arg"));
                    }
                    // Native values are integers, so truncation is identity.
                    self.emit_expr(&args[0], reg)?;
                    return Ok(());
                }
                if upper == "RND" {
                    if args.len() > 1 {
                        return Err(BasicError::new("ARM compiler: RND takes 0 or 1 args"));
                    }
                    self.emit_rnd(args.first(), reg)?;
                    return Ok(());
                }
                if upper == "ROUND" {
                    self.emit_round(args, reg)?;
                    return Ok(());
                }
                if upper == "EVAL" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: EVAL takes 1 arg"));
                    }
                    match &args[0] {
                        Expr::Str(text) => {
                            let parsed = parse_expression(text)?;
                            self.emit_expr(&parsed, reg)?;
                        }
                        _ => {
                            return Err(BasicError::new(
                                "ARM compiler: EVAL requires a string literal",
                            ))
                        }
                    }
                    return Ok(());
                }
                if upper == "VAL" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: VAL takes 1 arg"));
                    }
                    self.emit_val(&args[0], reg)?;
                    return Ok(());
                }
                if upper == "INSTR" {
                    if args.len() != 2 && args.len() != 3 {
                        return Err(BasicError::new("ARM compiler: INSTR takes 2 or 3 args"));
                    }
                    self.emit_instr(args, reg)?;
                    return Ok(());
                }
                if upper == "LEN" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: LEN takes 1 arg"));
                    }
                    match &args[0] {
                        Expr::Str(s) => {
                            self.emit_imm(reg, s.len() as i64)?;
                            return Ok(());
                        }
                        Expr::Var(v) if v.ends_with('$') => {
                            let key = v.to_ascii_uppercase();
                            let report_offset = (key == "REPORT$").then(|| self.error_cell(2));
                            if let Some(offset) = self
                                .private_str_slots
                                .get(&key)
                                .copied()
                                .or_else(|| self.global_str_slots.get(&key).copied())
                                .or(report_offset)
                            {
                                // ptr at offset, len at offset+word
                                let addr = 3u32;
                                let word = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
                                self.emit_adr(addr, offset + word);
                                self.emit_load_base(reg, addr)?;
                            } else {
                                let slot = *self.str_slots.get(&key).ok_or_else(|| {
                                    BasicError::new("ARM compiler: string variable")
                                })?;
                                self.emit_load(reg, slot + 1)?;
                            }
                            return Ok(());
                        }
                        other if self.is_string_expr(other) => {
                            self.emit_string_value_to(other, 3, 4)?;
                            self.emit_move(reg, 4)?;
                            if self.is_allocated_string_expr(other) {
                                self.emit_munmap_regs(3, 4, reg)?;
                            }
                            return Ok(());
                        }
                        _ => {
                            return Err(BasicError::new(
                                "ARM compiler: LEN supports string expressions",
                            ))
                        }
                    }
                }
                if upper == "ASC" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: ASC takes 1 arg"));
                    }
                    match &args[0] {
                        Expr::Str(s) => {
                            let b = s.as_bytes().first().copied().unwrap_or(0) as i64;
                            self.emit_imm(reg, b)?;
                            return Ok(());
                        }
                        Expr::Var(v) if v.ends_with('$') => {
                            let key = v.to_ascii_uppercase();
                            let report_offset = (key == "REPORT$").then(|| self.error_cell(2));
                            if let Some(offset) = self
                                .private_str_slots
                                .get(&key)
                                .copied()
                                .or_else(|| self.global_str_slots.get(&key).copied())
                                .or(report_offset)
                            {
                                self.emit_adr(3, offset); // address of ptr cell
                                self.emit_load_base(6, 3)?; // source ptr
                                match self.mode {
                                    ArmMode::Arm64 => self.emit_word(
                                        0x3940_0000 | (6 << 5) | reg,
                                        format!("ldrb w{}, [x6]", reg),
                                    ),
                                    ArmMode::Arm32 => self.emit_word(
                                        0xE5D6_0000 | (reg << 12),
                                        format!("ldrb r{}, [r6]", reg),
                                    ),
                                }
                            } else {
                                let slot = *self.str_slots.get(&key).ok_or_else(|| {
                                    BasicError::new("ARM compiler: string variable")
                                })?;
                                self.emit_load(3, slot)?; // ptr
                                match self.mode {
                                    ArmMode::Arm64 => self.emit_word(
                                        0x3940_0060 | (3 << 5) | reg,
                                        format!("ldrb w{}, [x3]", reg),
                                    ),
                                    ArmMode::Arm32 => self.emit_word(
                                        0xE5D3_0000 | (reg << 12),
                                        format!("ldrb r{}, [r3]", reg),
                                    ),
                                }
                            }
                            return Ok(());
                        }

                        other if self.is_string_expr(other) => {
                            let read_byte = self.new_label();
                            let invalid = self.new_label();
                            let done = self.new_label();
                            self.emit_string_value_to(other, 1, 2)?;
                            self.emit_cmp_imm(2, 0);
                            self.emit_bcond_label(0, invalid); // eq
                            self.place_label(read_byte);
                            match self.mode {
                                ArmMode::Arm64 => {
                                    self.emit_word(
                                        0x3940_0020 | reg,
                                        format!("ldrb w{}, [x1]", reg),
                                    );
                                }
                                ArmMode::Arm32 => {
                                    self.emit_word(
                                        0xE5D1_0000 | (reg << 12),
                                        format!("ldrb r{}, [r1]", reg),
                                    );
                                }
                            }
                            if self.is_allocated_string_expr(other) {
                                self.emit_munmap_regs(1, 2, reg)?;
                            }
                            self.emit_branch(done);
                            self.place_label(invalid);
                            self.emit_imm(reg, 0)?;
                            self.place_label(done);
                            return Ok(());
                        }
                        _ => {
                            return Err(BasicError::new(
                                "ARM compiler: ASC supports string expressions",
                            ))
                        }
                    }
                }
                if upper == "USR" {
                    if args.len() != 1 {
                        return Err(BasicError::new("ARM compiler: USR takes 1 arg"));
                    }
                    self.emit_usr_call(&args[0])?;
                    if reg != 0 {
                        self.emit_move(reg, 0)?;
                    }
                    return Ok(());
                }
                if self.arrays.contains_key(&upper) {
                    return self.emit_array_load(name, args, reg);
                }
                let key = upper.strip_prefix("FN").unwrap_or(&upper).replace('.', "_");
                let Some(label) = self.functions.get(&key).copied() else {
                    return Err(BasicError::new(format!(
                        "ARM compiler: unsupported call {name}"
                    )));
                };
                let max = if self.mode == ArmMode::Arm32 { 4 } else { 8 };
                if args.len() > max {
                    return Err(BasicError::new("ARM compiler: too many call arguments"));
                }
                let allocated_inputs = self.emit_call_args(args)?;
                self.emit_call(label);
                if !allocated_inputs.is_empty() {
                    self.emit_move(11, 0)?; // preserve numeric FN result
                    self.emit_reclaim_call_args(allocated_inputs)?;
                    self.emit_move(0, 11)?;
                }
                if reg != 0 {
                    self.emit_move(reg, 0)?;
                }
            }
            Expr::Var(name) => {
                let key = name.to_ascii_uppercase();
                if key == "TRUE" {
                    self.emit_imm(reg, -1)?;
                    return Ok(());
                }
                if key == "FALSE" {
                    self.emit_imm(reg, 0)?;
                    return Ok(());
                }
                if key == "ERR" {
                    let off = self.error_cell(0);
                    self.emit_load_private_num(reg, off)?;
                    return Ok(());
                }
                if key == "ERL" {
                    let off = self.error_cell(1);
                    self.emit_load_private_num(reg, off)?;
                    return Ok(());
                }
                self.emit_load_var_num(reg, name)?;
            }
            _ => {
                return Err(BasicError::new(
                    "ARM compiler: expression is not native yet",
                ))
            }
        }
        Ok(())
    }

    fn new_label(&mut self) -> usize {
        let label = self.next_label;
        self.next_label += 1;
        label
    }

    fn place_label(&mut self, label: usize) {
        self.labels.insert(label, self.bytes.len());
        self.asm.push(format!("L{}:", label));
    }

    fn emit_branch(&mut self, label: usize) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x1400_0000, format!("b L{}", label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::B,
                    reg: 0,
                });
            }
            ArmMode::Arm32 => {
                self.emit_word(0xEA00_0000, format!("b L{}", label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::B,
                    reg: 0,
                });
            }
        }
    }

    fn emit_cbz(&mut self, reg: u32, label: usize, nonzero: bool) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                let base = if nonzero { 0xB500_0000 } else { 0xB400_0000 };
                self.emit_word(
                    base | reg,
                    format!(
                        "{} x{}, L{}",
                        if nonzero { "cbnz" } else { "cbz" },
                        reg,
                        label
                    ),
                );
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: if nonzero {
                        FixupKind::Cbnz
                    } else {
                        FixupKind::Cbz
                    },
                    reg,
                });
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE350_0000 | (reg << 16), format!("cmp r{}, #0", reg));
                let at = self.bytes.len();
                let cond = if nonzero { 0x1u32 } else { 0x0u32 }; // NE / EQ
                let name = if nonzero { "bne" } else { "beq" };
                self.emit_word((cond << 28) | 0x0A00_0000, format!("{} L{}", name, label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::Cond(cond),
                    reg: 0,
                });
            }
        }
    }

    fn emit_pow(&mut self) -> Result<()> {
        // Input: r0 = base, r1 = exponent. Output: r0 = base^exponent for
        // exponent >= 0 by repeated multiplication (0^0 = 1, matching
        // hosted powf); negative exponents yield 0 (native integer model).
        let loop_label = self.new_label();
        let neg_label = self.new_label();
        let done_label = self.new_label();
        self.emit_imm(2, 1)?; // result
        self.emit_cmp_imm(1, 0);
        self.emit_bcond_label(0, done_label); // eq => exponent 0
        self.emit_bcond_label(0xB, neg_label); // lt => negative exponent
        self.place_label(loop_label);
        self.emit_binop(BinOp::Mul, 2, 0)?;
        self.emit_sub_imm(1, 1, 1)?;
        self.emit_cmp_imm(1, 0);
        self.emit_bcond_label(1, loop_label); // ne
        self.emit_branch(done_label);
        self.place_label(neg_label);
        self.emit_imm(2, 0)?;
        self.place_label(done_label);
        self.emit_move(0, 2)
    }

    fn emit_binop(&mut self, op: BinOp, dst: u32, rhs: u32) -> Result<()> {
        match (self.mode, op) {
            (ArmMode::Arm64, BinOp::Add) => {
                self.emit_word(
                    0x8B00_0000 | (rhs << 16) | (dst << 5) | dst,
                    format!("add x{}, x{}, x{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm64, BinOp::Sub) => {
                self.emit_word(
                    0xCB00_0000 | (rhs << 16) | (dst << 5) | dst,
                    format!("sub x{}, x{}, x{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm64, BinOp::Mul) => {
                self.emit_word(
                    0x9B00_0000 | (rhs << 16) | (0x1F << 10) | (dst << 5) | dst,
                    format!("mul x{}, x{}, x{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm64, BinOp::IDiv) => {
                self.emit_word(
                    0x9AC0_0C00 | (rhs << 16) | (dst << 5) | dst,
                    format!("sdiv x{}, x{}, x{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm64, BinOp::Mod) => {
                // x6 = dst / rhs; dst = dst - x6 * rhs
                self.emit_word(
                    0x9AC0_0C00 | (rhs << 16) | (dst << 5) | 6,
                    format!("sdiv x6, x{}, x{}", dst, rhs),
                );
                self.emit_word(
                    0x9B00_0000 | (rhs << 16) | (0x1F << 10) | (6 << 5) | 6,
                    format!("mul x6, x6, x{}", rhs),
                );
                self.emit_word(
                    0xCB00_0000 | (6 << 16) | (dst << 5) | dst,
                    format!("sub x{}, x{}, x6", dst, dst),
                );
            }
            (ArmMode::Arm32, BinOp::Add) => {
                self.emit_word(
                    0xE080_0000 | (dst << 16) | (dst << 12) | rhs,
                    format!("add r{}, r{}, r{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm32, BinOp::Sub) => {
                self.emit_word(
                    0xE040_0000 | (dst << 16) | (dst << 12) | rhs,
                    format!("sub r{}, r{}, r{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm32, BinOp::Mul) => {
                self.emit_word(
                    0xE000_0090 | (dst << 16) | (rhs << 8) | dst,
                    format!("mul r{}, r{}, r{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm32, BinOp::IDiv) => {
                self.emit_word(
                    0xE710_F010 | (dst << 16) | (rhs << 8) | dst,
                    format!("sdiv r{}, r{}, r{}", dst, dst, rhs),
                );
            }
            (ArmMode::Arm32, BinOp::Mod) => {
                // r6 = dst / rhs; r6 = r6 * rhs; dst = dst - r6
                self.emit_word(
                    0xE710_F010 | (6 << 16) | (rhs << 8) | dst,
                    format!("sdiv r6, r{}, r{}", dst, rhs),
                );
                self.emit_word(
                    0xE000_0090 | (6 << 16) | (rhs << 8) | 6,
                    format!("mul r6, r6, r{}", rhs),
                );
                self.emit_word(
                    0xE040_0000 | (dst << 16) | (dst << 12) | 6,
                    format!("sub r{}, r{}, r6", dst, dst),
                );
            }
            _ => {
                return Err(BasicError::new(
                    "ARM compiler: unsupported binary operation in call context",
                ))
            }
        }
        Ok(())
    }

    fn emit_array_base(&mut self, array: &ArraySlot, dst: u32) -> Result<()> {
        if let Some(offset) = array.data_offset {
            self.emit_adr(dst, offset);
            Ok(())
        } else {
            let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
            let base_offset = (array.base * slot_size) as u32;
            self.emit_add_imm(dst, self.stack_pointer_reg(), base_offset)
        }
    }

    fn emit_load_array_slot(&mut self, reg: u32, array: &ArraySlot, index: usize) -> Result<()> {
        if let Some(offset) = array.data_offset {
            let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
            self.emit_adr(12, offset + index * slot_size);
            self.emit_load_base(reg, 12)
        } else {
            self.emit_load(reg, array.base + index)
        }
    }

    fn emit_store_array_slot(&mut self, reg: u32, array: &ArraySlot, index: usize) -> Result<()> {
        if let Some(offset) = array.data_offset {
            let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
            self.emit_adr(12, offset + index * slot_size);
            self.emit_store_base(reg, 12)
        } else {
            self.emit_store(reg, array.base + index)
        }
    }

    fn emit_array_load(&mut self, name: &str, args: &[Expr], reg: u32) -> Result<()> {
        if args.is_empty() || args.len() > 2 {
            return Err(BasicError::new(
                "ARM compiler: 1-D/2-D array index required",
            ));
        }
        let array = *self
            .arrays
            .get(&name.to_ascii_uppercase())
            .ok_or_else(|| BasicError::new("ARM compiler: array"))?;
        self.emit_expr(&args[0], 0)?;
        if args.len() == 2 {
            self.emit_expr(&args[1], 1)?;
            self.emit_imm(2, array.stride as i64)?;
            self.emit_binop(BinOp::Mul, 0, 2)?;
            self.emit_add_regs(0, 0, 1);
        }
        for _ in 0..if self.mode == ArmMode::Arm64 { 3 } else { 2 } {
            self.emit_add_regs(0, 0, 0);
        }
        self.emit_array_base(&array, 2)?;
        self.emit_add_regs(2, 2, 0);
        self.emit_load_base(reg, 2)?;
        Ok(())
    }

    fn emit_array_element_address(
        &mut self,
        name: &str,
        indices: &[Expr],
        addr_reg: u32,
    ) -> Result<()> {
        if indices.is_empty() || indices.len() > 2 {
            return Err(BasicError::new(
                "ARM compiler: array requires 1-D/2-D index",
            ));
        }
        let key = name.to_ascii_uppercase();
        let array = *self
            .arrays
            .get(&key)
            .ok_or_else(|| BasicError::new("ARM compiler: array"))?;
        self.emit_expr(&indices[0], 0)?;
        if indices.len() == 2 {
            self.emit_expr(&indices[1], 1)?;
            self.emit_imm(2, array.stride as i64)?;
            self.emit_binop(BinOp::Mul, 0, 2)?;
            self.emit_add_regs(0, 0, 1);
        }
        let numeric_shifts = if self.mode == ArmMode::Arm64 { 3 } else { 2 };
        let shifts = numeric_shifts + usize::from(key.ends_with('$'));
        for _ in 0..shifts {
            self.emit_add_regs(0, 0, 0);
        }
        self.emit_array_base(&array, addr_reg)?;
        self.emit_add_regs(addr_reg, addr_reg, 0);
        Ok(())
    }

    fn emit_array_load_string(
        &mut self,
        name: &str,
        args: &[Expr],
        ptr_reg: u32,
        len_reg: u32,
    ) -> Result<()> {
        if args.is_empty() || args.len() > 2 {
            return Err(BasicError::new(
                "ARM compiler: string array requires 1-D/2-D index",
            ));
        }
        let array = *self
            .arrays
            .get(&name.to_ascii_uppercase())
            .ok_or_else(|| BasicError::new("ARM compiler: string array"))?;
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let addr = 12u32;

        self.emit_expr(&args[0], 0)?; // first index
        if args.len() == 2 {
            self.emit_expr(&args[1], 1)?;
            self.emit_imm(2, array.stride as i64)?;
            self.emit_binop(BinOp::Mul, 0, 2)?;
            self.emit_add_regs(0, 0, 1);
        }
        // byte offset = element_index * (2 * slot_size)
        let shifts = if self.mode == ArmMode::Arm64 { 3 } else { 2 } + 1;
        for _ in 0..shifts {
            self.emit_add_regs(0, 0, 0);
        }
        self.emit_array_base(&array, addr)?;
        self.emit_add_regs(addr, addr, 0);
        self.emit_load_base(ptr_reg, addr)?;
        self.emit_add_imm(addr, addr, slot_size as u32)?;
        self.emit_load_base(len_reg, addr)?;
        Ok(())
    }

    fn emit_array_store_string(
        &mut self,
        name: &str,
        indices: &[Expr],
        value: &Expr,
    ) -> Result<()> {
        if indices.is_empty() || indices.len() > 2 {
            return Err(BasicError::new(
                "ARM compiler: string array requires 1-D/2-D index",
            ));
        }
        let array = *self
            .arrays
            .get(&name.to_ascii_uppercase())
            .ok_or_else(|| BasicError::new("ARM compiler: string array"))?;
        let saved_cursor = self.temp_cursor;
        let src_ptr_slot = self.temp_base + self.temp_cursor;
        let src_len_slot = src_ptr_slot + 1;
        self.temp_cursor += 2;
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let addr = 12u32;

        self.emit_string_value_to(value, 1, 2)?;
        self.emit_store(1, src_ptr_slot)?;
        self.emit_store(2, src_len_slot)?;
        self.emit_expr(&indices[0], 0)?; // first index
        if indices.len() == 2 {
            self.emit_expr(&indices[1], 1)?;
            self.emit_imm(2, array.stride as i64)?;
            self.emit_binop(BinOp::Mul, 0, 2)?;
            self.emit_add_regs(0, 0, 1);
        }
        let shifts = if self.mode == ArmMode::Arm64 { 3 } else { 2 } + 1;
        for _ in 0..shifts {
            self.emit_add_regs(0, 0, 0);
        }
        self.emit_array_base(&array, addr)?;
        self.emit_add_regs(addr, addr, 0);
        self.emit_load(1, src_ptr_slot)?;
        self.emit_store_base(1, addr)?;
        self.emit_add_imm(addr, addr, slot_size as u32)?;
        self.emit_load(2, src_len_slot)?;
        self.emit_store_base(2, addr)?;
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_array_swap(
        &mut self,
        left_name: &str,
        left_indices: &[Expr],
        right_name: &str,
        right_indices: &[Expr],
    ) -> Result<()> {
        let left_key = left_name.to_ascii_uppercase();
        let right_key = right_name.to_ascii_uppercase();
        if left_key.ends_with('$') != right_key.ends_with('$') {
            return Err(BasicError::new("ARM compiler: SWAP type mismatch"));
        }
        let saved_cursor = self.temp_cursor;
        let temp_slot = self.temp_base + self.temp_cursor;
        self.temp_cursor += 1;

        self.emit_array_element_address(left_name, left_indices, 12)?;
        self.emit_store(12, temp_slot)?;
        self.emit_array_element_address(right_name, right_indices, 12)?;
        self.emit_load(3, temp_slot)?; // left address
                                       // right address in 12 -> reg4; output regs3/4 hold left/right addresses.
        self.emit_move(4, 12)?;
        let word_count = if left_key.ends_with('$') { 2 } else { 1 };
        let off = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        for _ in 0..word_count {
            self.emit_load_base(0, 3)?;
            self.emit_load_base(1, 4)?;
            self.emit_store_base(1, 3)?;
            self.emit_store_base(0, 4)?;
            if word_count > 1 {
                self.emit_add_imm(3, 3, off as u32)?;
                self.emit_add_imm(4, 4, off as u32)?;
            }
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_array_store(&mut self, name: &str, indices: &[Expr], value: &Expr) -> Result<()> {
        let array = *self
            .arrays
            .get(&name.to_ascii_uppercase())
            .ok_or_else(|| BasicError::new("ARM compiler: array"))?;
        self.emit_expr(value, 0)?;
        self.emit_expr(&indices[0], 1)?;
        if indices.len() == 2 {
            self.emit_expr(&indices[1], 2)?;
            self.emit_imm(3, array.stride as i64)?;
            self.emit_binop(BinOp::Mul, 1, 3)?;
            self.emit_add_regs(1, 1, 2);
        }
        for _ in 0..if self.mode == ArmMode::Arm64 { 3 } else { 2 } {
            self.emit_add_regs(1, 1, 1);
        }
        self.emit_array_base(&array, 2)?;
        self.emit_add_regs(2, 2, 1);
        self.emit_store_base(0, 2)?;
        Ok(())
    }

    fn emit_add_regs(&mut self, dst: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x8B00_0000 | (rm << 16) | (rn << 5) | dst,
                format!("add x{}, x{}, x{}", dst, rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE080_0000 | (rn << 16) | (dst << 12) | rm,
                format!("add r{}, r{}, r{}", dst, rn, rm),
            ),
        }
    }

    fn emit_add_imm(&mut self, dst: u32, rn: u32, imm: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9100_0000 | (imm << 10) | (rn << 5) | dst,
                format!("add x{}, x{}, #{}", dst, rn, imm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE280_0000 | (rn << 16) | (dst << 12) | imm,
                format!("add r{}, r{}, #{}", dst, rn, imm),
            ),
        }
        Ok(())
    }

    fn emit_load_base(&mut self, dst: u32, base: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xF940_0000 | (base << 5) | dst,
                format!("ldr x{}, [x{}]", dst, base),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE590_0000 | (base << 16) | (dst << 12),
                format!("ldr r{}, [r{}]", dst, base),
            ),
        }
        Ok(())
    }

    fn emit_store_base(&mut self, src: u32, base: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xF900_0000 | (base << 5) | src,
                format!("str x{}, [x{}]", src, base),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE580_0000 | (base << 16) | (src << 12),
                format!("str r{}, [r{}]", src, base),
            ),
        }
        Ok(())
    }

    fn emit_call_args(&mut self, args: &[Expr]) -> Result<Vec<(usize, usize)>> {
        let mut allocated_string_slots = Vec::new();
        let has_calls = args.iter().any(contains_call);
        let has_allocated_strings = args.iter().any(|arg| self.is_allocated_string_expr(arg));
        if has_calls || has_allocated_strings {
            let base = self.temp_cursor;
            for arg in args {
                if self.is_string_expr(arg) {
                    self.emit_string_value(arg)?; // ptr r1,len r2
                    let pslot = self.temp_base + self.temp_cursor;
                    self.temp_cursor += 1;
                    self.emit_store(1, pslot)?;
                    let lslot = self.temp_base + self.temp_cursor;
                    self.temp_cursor += 1;
                    self.emit_store(2, lslot)?;
                    if self.is_allocated_string_expr(arg) {
                        allocated_string_slots.push((pslot, lslot));
                    }
                } else {
                    self.emit_expr(arg, 0)?;
                    let slot = self.temp_base + self.temp_cursor;
                    self.temp_cursor += 1;
                    self.emit_store(0, slot)?;
                }
            }
            let mut reg = 0u32;
            let mut si = 0usize;
            for arg in args {
                if self.is_string_expr(arg) {
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                } else {
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                }
            }
            self.temp_cursor = base;
        } else {
            let mut reg = 0u32;
            for arg in args {
                if self.is_string_expr(arg) {
                    self.emit_string_value_to(arg, reg, reg + 1)?;
                    reg += 2;
                } else {
                    self.emit_expr(arg, reg)?;
                    reg += 1;
                }
            }
        }
        Ok(allocated_string_slots)
    }

    fn emit_reclaim_call_args(&mut self, slots: Vec<(usize, usize)>) -> Result<()> {
        for (ptr_slot, len_slot) in slots {
            self.emit_munmap_slots(ptr_slot, len_slot)?;
        }
        Ok(())
    }

    fn emit_slot_addr(&mut self, dst: u32, slot: usize) -> Result<()> {
        let offset = (slot * if self.mode == ArmMode::Arm64 { 8 } else { 4 }) as u32;
        self.emit_add_imm(dst, self.stack_pointer_reg(), offset)
    }

    fn stack_pointer_reg(&self) -> u32 {
        match self.mode {
            ArmMode::Arm64 => 31,
            ArmMode::Arm32 => 13,
        }
    }

    fn emit_move(&mut self, dst: u32, src: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                let word = 0x9100_0000 | (src << 5) | dst;
                self.emit_word(word, format!("mov x{}, x{}", dst, src));
            }
            ArmMode::Arm32 => {
                let word = 0xE1A0_0000 | (dst << 12) | src;
                self.emit_word(word, format!("mov r{}, r{}", dst, src));
            }
        }
        Ok(())
    }

    fn emit_string_case_eq(
        &mut self,
        expr: &Expr,
        selector_ptr_slot: usize,
        selector_len_slot: usize,
        match_label: usize,
    ) -> Result<()> {
        // Compare selector (stored) to expr string. Branch to match_label on equality.
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let expr_ptr_slot = base;
        let expr_len_slot = base + 1;
        let i_slot = base + 2;
        self.temp_cursor += 3;
        let is_alloc = self.is_allocated_string_expr(expr);
        self.emit_string_value_to(expr, 1, 2)?;
        self.emit_store(1, expr_ptr_slot)?;
        self.emit_store(2, expr_len_slot)?;

        let no_match = self.new_label();
        let cleanup_match = self.new_label();
        // lengths must match
        self.emit_load(3, selector_len_slot)?;
        self.emit_load(4, expr_len_slot)?;
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(1, no_match); // ne => no match

        // byte compare loop
        let loop_label = self.new_label();
        self.emit_imm(5, 0)?;
        self.emit_store(5, i_slot)?;
        self.place_label(loop_label);
        self.emit_load(5, i_slot)?;
        self.emit_load(3, selector_len_slot)?;
        self.emit_cmp_reg(5, 3);
        self.emit_bcond_label(0, cleanup_match); // eq => all bytes matched

        // load selector byte (addr = base+index)
        self.emit_load(8, selector_ptr_slot)?;
        self.emit_add_regs(8, 8, 5);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0106, "ldrb w6, [x8]"),
            ArmMode::Arm32 => self.emit_word(0xE5D8_6000, "ldrb r6, [r8]"),
        }
        // load expr byte
        self.emit_load(9, expr_ptr_slot)?;
        self.emit_add_regs(9, 9, 5);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0127, "ldrb w7, [x9]"),
            ArmMode::Arm32 => self.emit_word(0xE5D9_7000, "ldrb r7, [r9]"),
        }
        self.emit_cmp_reg(6, 7);
        self.emit_bcond_label(1, no_match); // ne
                                            // i++
        self.emit_load(5, i_slot)?;
        self.emit_add_imm(5, 5, 1)?;
        self.emit_store(5, i_slot)?;
        self.emit_branch(loop_label);

        self.place_label(cleanup_match);
        if is_alloc {
            self.emit_munmap_slots(expr_ptr_slot, expr_len_slot)?;
        }
        self.emit_branch(match_label);

        self.place_label(no_match);
        if is_alloc {
            self.emit_munmap_slots(expr_ptr_slot, expr_len_slot)?;
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_string_case_order(
        &mut self,
        op: BinOp,
        expr: &Expr,
        selector_ptr_slot: usize,
        selector_len_slot: usize,
        match_label: usize,
    ) -> Result<()> {
        // Lexicographically compare stored selector (S) to expr string (T).
        // Branch to match_label when S op T holds; fall through otherwise.
        if !matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            return Err(BasicError::new("ARM compiler: bad string CASE ordering"));
        }
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let expr_ptr_slot = base;
        let expr_len_slot = base + 1;
        let i_slot = base + 2;
        self.temp_cursor += 3;
        let is_alloc = self.is_allocated_string_expr(expr);
        self.emit_string_value_to(expr, 1, 2)?;
        self.emit_store(1, expr_ptr_slot)?;
        self.emit_store(2, expr_len_slot)?;

        let true_path = self.new_label();
        let false_path = self.new_label();
        let byte_diff = self.new_label();
        let length_decision = self.new_label();
        let loop_label = self.new_label();
        let min_ready = self.new_label();

        // reg3 = min(selector_len, expr_len)
        self.emit_load(3, selector_len_slot)?;
        self.emit_load(4, expr_len_slot)?;
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xD, min_ready); // le => selector len is min
        self.emit_move(3, 4)?;
        self.place_label(min_ready);

        self.emit_imm(5, 0)?;
        self.emit_store(5, i_slot)?;
        self.place_label(loop_label);
        self.emit_load(5, i_slot)?;
        self.emit_cmp_reg(5, 3);
        self.emit_bcond_label(0, length_decision); // eq => common prefix exhausted

        self.emit_load(8, selector_ptr_slot)?;
        self.emit_add_regs(8, 8, 5);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0106, "ldrb w6, [x8]"),
            ArmMode::Arm32 => self.emit_word(0xE5D8_6000, "ldrb r6, [r8]"),
        }
        self.emit_load(9, expr_ptr_slot)?;
        self.emit_add_regs(9, 9, 5);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0127, "ldrb w7, [x9]"),
            ArmMode::Arm32 => self.emit_word(0xE5D9_7000, "ldrb r7, [r9]"),
        }
        self.emit_cmp_reg(6, 7);
        self.emit_bcond_label(1, byte_diff); // ne
        self.emit_load(5, i_slot)?;
        self.emit_add_imm(5, 5, 1)?;
        self.emit_store(5, i_slot)?;
        self.emit_branch(loop_label);

        self.place_label(byte_diff);
        let byte_cond = match op {
            BinOp::Lt | BinOp::Le => 0xB, // selector byte < expr byte
            BinOp::Gt | BinOp::Ge => 0xC, // selector byte > expr byte
            _ => unreachable!(),
        };
        self.emit_bcond_label(byte_cond, true_path);
        self.emit_branch(false_path);

        self.place_label(length_decision);
        self.emit_load(3, selector_len_slot)?;
        self.emit_load(4, expr_len_slot)?;
        self.emit_cmp_reg(3, 4);
        let len_cond = match op {
            BinOp::Lt => 0xB,
            BinOp::Le => 0xD,
            BinOp::Gt => 0xC,
            BinOp::Ge => 0xA,
            _ => unreachable!(),
        };
        self.emit_bcond_label(len_cond, true_path);
        self.emit_branch(false_path);

        self.place_label(true_path);
        if is_alloc {
            self.emit_munmap_slots(expr_ptr_slot, expr_len_slot)?;
        }
        self.emit_branch(match_label);

        self.place_label(false_path);
        if is_alloc {
            self.emit_munmap_slots(expr_ptr_slot, expr_len_slot)?;
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_adr_label(&mut self, reg: u32, label: usize) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x1000_0000 | reg, format!("adr x{}, L{}", reg, label));
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE300_0000 | (reg << 12), format!("movw r{}, #0", reg));
                self.emit_word(0xE340_0000 | (reg << 12), format!("movt r{}, #0", reg));
            }
        }
        self.fixups.push(Fixup {
            at,
            label,
            kind: FixupKind::AdrLabel,
            reg,
        });
    }

    fn emit_adr(&mut self, reg: u32, data_offset: usize) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(
                    0x1000_0000 | reg,
                    format!("adr x{}, data+{}", reg, data_offset),
                );
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE300_0000 | (reg << 12), format!("movw r{}, #0", reg));
                self.emit_word(0xE340_0000 | (reg << 12), format!("movt r{}, #0", reg));
            }
        }
        self.data_fixups.push((at, data_offset, reg));
    }

    fn emit_load_private_pair(&mut self, ptr_reg: u32, len_reg: u32, offset: usize) -> Result<()> {
        let addr = 12u32;
        let word = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        self.emit_adr(addr, offset);
        self.emit_load_base(ptr_reg, addr)?;
        self.emit_add_imm(addr, addr, word as u32)?;
        self.emit_load_base(len_reg, addr)?;
        Ok(())
    }

    fn emit_store_private_pair(&mut self, ptr_reg: u32, len_reg: u32, offset: usize) -> Result<()> {
        let addr = 12u32;
        let word = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        self.emit_adr(addr, offset);
        self.emit_store_base(ptr_reg, addr)?;
        self.emit_add_imm(addr, addr, word as u32)?;
        self.emit_store_base(len_reg, addr)?;
        Ok(())
    }

    fn emit_store_string_var(&mut self, name: &str, ptr_reg: u32, len_reg: u32) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.private_str_slots.get(&key).copied() {
            self.emit_store_private_pair(ptr_reg, len_reg, offset)?;
        } else if let Some(slot) = self.str_slots.get(&key).copied() {
            self.emit_store_pair_slot(ptr_reg, len_reg, slot)?;
        } else if let Some(offset) = self.global_str_slots.get(&key).copied() {
            self.emit_store_private_pair(ptr_reg, len_reg, offset)?;
        } else {
            return Err(BasicError::new("ARM compiler: string variable"));
        }
        Ok(())
    }

    fn emit_store_pair_slot(&mut self, ptr_reg: u32, len_reg: u32, slot: usize) -> Result<()> {
        self.emit_store(ptr_reg, slot)?;
        self.emit_store(len_reg, slot + 1)?;
        Ok(())
    }

    fn write_string_var(&mut self, name: &str) -> Result<()> {
        self.emit_load_string_var_pair(name, 1, 2)?;
        self.emit_write()
    }

    fn patch_data(&mut self) -> Result<()> {
        // Align the .data region to 8 bytes so 64-bit slots are
        // naturally aligned (strict-alignment targets fault on
        // unaligned accesses; QEMU TCG tolerates them). The ELF
        // headers are 120 (Arm64) / 84 (Arm32) bytes, so padding the
        // code here keeps Arm64 data 8-aligned and Arm32 data
        // 4-aligned (its slots are 4 bytes wide). The padding sits
        // past the last emitted instruction and is never executed.
        while !self.bytes.len().is_multiple_of(8) {
            self.emit_word(0, ".fill 0");
        }
        let code_len = self.bytes.len();
        for (at, data_offset, reg) in self.data_fixups.clone() {
            let target = code_len + data_offset;
            let delta = target as isize - at as isize;
            match self.mode {
                ArmMode::Arm64 => {
                    if !(-(1 << 20)..(1 << 20)).contains(&delta) {
                        return Err(BasicError::new("ARM compiler: string data out of range"));
                    }
                    let imm = delta as i32;
                    let word = 0x1000_0000
                        | (((imm & 3) as u32) << 29)
                        | ((((imm >> 2) as u32) & 0x7FFFF) << 5)
                        | reg;
                    self.write_word(at, word)?;
                }
                ArmMode::Arm32 => {
                    // ARM32 data-processing immediates cannot encode arbitrary PC-relative
                    // byte offsets. Generated Linux ELFs are linked at 0x400000; use
                    // absolute addresses in MOVW/MOVT pairs instead.
                    let elf_base: usize = if self.baremetal {
                        0x4000_0000
                    } else {
                        0x400_000
                    };
                    const HEADER_LEN: usize = 52 + 32;
                    let runtime_target = elf_base + HEADER_LEN + target;
                    let low = (runtime_target & 0xFFFF) as u32;
                    let high = ((runtime_target >> 16) & 0xFFFF) as u32;
                    let movw =
                        0xE300_0000 | (((low >> 12) & 0xF) << 16) | (reg << 12) | (low & 0xFFF);
                    let movt =
                        0xE340_0000 | (((high >> 12) & 0xF) << 16) | (reg << 12) | (high & 0xFFF);
                    self.write_word(at, movw)?;
                    self.write_word(at + 4, movt)?;
                }
            }
        }
        // Absolute-address initialisers (bare DIM reserve variables,
        // the ASM cave/P% cell): write the linked VA into the slot.
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let (elf_base, header_len): (u64, u64) = match (self.mode, self.baremetal) {
            (_, true) => (
                0x4000_0000,
                if self.mode == ArmMode::Arm64 { 120 } else { 84 },
            ),
            (_, false) => (
                0x400_000,
                if self.mode == ArmMode::Arm64 { 120 } else { 84 },
            ),
        };
        for (slot_off, target_off) in self.data_addr_fixups.clone() {
            let va = elf_base + header_len + code_len as u64 + target_off as u64;
            let bytes = va.to_le_bytes();
            self.data[slot_off..slot_off + slot_size].copy_from_slice(&bytes[..slot_size]);
        }
        let data = std::mem::take(&mut self.data);
        self.bytes.extend(data);
        Ok(())
    }

    fn emit_print(&mut self, items: &[PrintItem], newline: bool) -> Result<()> {
        for item in items {
            let root_allocated_output = self.is_allocated_string_expr(&item.expr);
            match &item.expr {
                Expr::Binary(BinOp::Add, left, right)
                    if self.is_string_expr(left) || self.is_string_expr(right) =>
                {
                    true
                }
                Expr::Call(name, args)
                    if name.eq_ignore_ascii_case("STRING$") && args.len() == 2 =>
                {
                    true
                }
                _ => false,
            };
            match &item.expr {
                Expr::Str(text) => self.write_string(text)?,
                Expr::Var(name) if name.ends_with('$') => self.write_string_var(name)?,
                Expr::Call(name, args) if name.eq_ignore_ascii_case("CHR$") && args.len() == 1 => {
                    self.emit_expr(&args[0], 0)?;
                    self.emit_print_chr()?;
                }
                expr if self.is_string_expr(expr) => {
                    self.emit_string_value(expr)?; // ptr in 1, len in 2
                    self.emit_write()?;
                }
                expr => {
                    self.emit_expr(expr, 0)?;
                    self.emit_print_int()?;
                }
            }
            if root_allocated_output {
                self.emit_munmap_output()?;
            }
            if item.sep == PrintSep::Comma {
                self.emit_pad_to_zone()?;
            }
        }
        if newline {
            self.write_string("\n")?;
        }
        Ok(())
    }

    fn write_string(&mut self, text: &str) -> Result<()> {
        let offset = self.data.len();
        self.data.extend_from_slice(text.as_bytes());
        self.emit_adr(1, offset);
        self.emit_imm(2, text.len() as i64)?;
        self.emit_write()
    }

    fn emit_munmap_regs(&mut self, ptr_reg: u32, len_reg: u32, result_reg: u32) -> Result<()> {
        if self.baremetal {
            return Ok(());
        }

        let skip = self.new_label();
        let done = self.new_label();
        // Preserve result_reg (usually already contains output length) across munmap.
        self.emit_move(11, result_reg)?;
        self.emit_cmp_imm(len_reg, 0);
        self.emit_bcond_label(0, skip); // len==0 output is not heap allocated
        self.emit_move(0, ptr_reg)?;
        self.emit_move(1, len_reg)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 215)?;
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 91)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        self.emit_branch(done);
        self.place_label(skip);
        self.place_label(done);
        self.emit_move(result_reg, 11)?;
        Ok(())
    }

    fn emit_munmap_slots(&mut self, ptr_slot: usize, len_slot: usize) -> Result<()> {
        if self.baremetal {
            return Ok(());
        }

        let skip = self.new_label();
        let done = self.new_label();
        self.emit_load(0, ptr_slot)?;
        self.emit_load(1, len_slot)?;
        self.emit_cmp_imm(1, 0);
        self.emit_bcond_label(0, skip); // len==0 output is not heap allocated
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 215)?; // __NR_munmap
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 91)?; // __NR_munmap
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        self.emit_branch(done);
        self.place_label(skip);
        self.place_label(done);
        Ok(())
    }

    fn emit_munmap_output(&mut self) -> Result<()> {
        if self.baremetal {
            return Ok(());
        }

        // regs10/11 hold original output ptr/len saved by emit_write.
        let skip = self.new_label();
        let done = self.new_label();
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xF100_017F, "cmp x11, #0"),
            ArmMode::Arm32 => self.emit_word(0xE35B_0000, "cmp r11, #0"),
        }
        self.emit_bcond_label(0, skip); // len==0 output is not heap allocated
        self.emit_move(0, 10)?;
        self.emit_move(1, 11)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 215)?; // __NR_munmap
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 91)?; // __NR_munmap
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        self.emit_branch(done);
        self.place_label(skip);
        self.place_label(done);
        Ok(())
    }

    fn emit_pad_to_zone(&mut self) -> Result<()> {
        let spaces_ready = self.new_label();
        let space_emit = self.new_label();
        let space_done = self.new_label();
        let space_offset = self.data.len();
        self.data.push(b' ');

        // spaces = 8 - (current_column %8); current_column is kept modulo 8.
        self.emit_adr(3, 0); // output-column reserved byte
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0066, "ldrb w6, [x3]"),
            ArmMode::Arm32 => self.emit_word(0xE5D3_6000, "ldrb r6, [r3]"),
        }
        self.emit_imm(12, 8)?; // spaces in reg12
        self.emit_cmp_imm(6, 0);
        self.emit_bcond_label(0, spaces_ready); // eq
        self.emit_sub_regs(12, 12, 6);
        self.place_label(spaces_ready);
        self.place_label(space_emit);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0, space_done);
        self.emit_adr(1, space_offset);
        self.emit_imm(2, 1)?;
        self.emit_write()?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(space_emit);
        self.place_label(space_done);
        Ok(())
    }

    fn emit_write(&mut self) -> Result<()> {
        // input regs1/2 = ptr/len. Track output column modulo 8 for PRINT commas.
        let scan = self.new_label();
        let scan_done = self.new_label();
        let check_newline = self.new_label();
        let increment = self.new_label();
        let not_wrapped = self.new_label();
        let advance = self.new_label();
        let fd_ready = self.new_label();
        let output_column_offset = 0usize;
        let output_fd_offset = self.ensure_output_fd();

        self.emit_move(10, 1)?;
        self.emit_move(11, 2)?; // preserve output ptr/len
        if self.baremetal {
            // PL011 UART0 on QEMU virt: poll FR.TXFF (bit 5) then store to DR.
            let uart_loop = self.new_label();
            let uart_poll = self.new_label();
            let uart_done = self.new_label();
            self.emit_imm(5, 0x0900_0018)?; // UARTFR
            self.emit_imm(6, 0x0900_0000)?; // UARTDR
            self.emit_imm(9, 32)?; // TXFF mask
            self.emit_imm(7, 0)?; // index
            self.place_label(uart_loop);
            self.emit_cmp_reg(7, 11);
            self.emit_bcond_label(0xA, uart_done); // ge => all bytes sent
            self.place_label(uart_poll);
            self.emit_load_base(8, 5)?;
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_word(0x8A00_0000 | (9 << 16) | (8 << 5) | 8, "and x8, x8, x9")
                }
                ArmMode::Arm32 => {
                    self.emit_word(0xE000_0000 | (8 << 16) | (8 << 12) | 9, "and r8, r8, r9")
                }
            }
            self.emit_cmp_imm(8, 0);
            self.emit_bcond_label(1, uart_poll); // ne => TX FIFO full, wait
            self.emit_move(4, 10)?;
            self.emit_add_regs(4, 4, 7);
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3940_0088, "ldrb w8, [x4]"),
                ArmMode::Arm32 => self.emit_word(0xE5D4_8000, "ldrb r8, [r4]"),
            }
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3900_00C8, "strb w8, [x6]"),
                ArmMode::Arm32 => self.emit_word(0xE5C6_8000, "strb r8, [r6]"),
            }
            self.emit_add_imm(7, 7, 1)?;
            self.emit_branch(uart_loop);
            self.place_label(uart_done);
        } else {
            // fd from the output cell (PRINT# target); 0 means stdout. Use r3 as
            // the address scratch: emit_pad_to_zone keeps its counter in r12
            // across emit_write calls.
            self.emit_adr(3, output_fd_offset);
            self.emit_load_base(0, 3)?;
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(1, fd_ready); // ne => configured fd
            self.emit_imm(0, 1)?;
            self.place_label(fd_ready);
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_imm(8, 64)?;
                    self.emit_word(0xD400_0001, "svc #0");
                }
                ArmMode::Arm32 => {
                    self.emit_imm(7, 4)?;
                    self.emit_word(0xEF00_0000, "svc #0");
                }
            }
        }

        self.emit_move(1, 10)?;
        self.emit_move(2, 11)?;
        self.emit_adr(4, output_column_offset); // reserved output-column byte
        self.place_label(scan);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, scan_done);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
            ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
        }
        self.emit_cmp_imm(3, 10); // '\n'
        self.emit_bcond_label(1, check_newline); // ne
                                                 // newline resets output column to zero
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_009F, "strb wzr, [x4]"),
            ArmMode::Arm32 => {
                self.emit_word(0xE3A0_5000, "mov r5, #0");
                self.emit_word(0xE5C4_5000, "strb r5, [r4]");
            }
        }
        self.emit_branch(advance);
        self.place_label(check_newline);
        self.emit_branch(increment);
        self.place_label(increment);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0085, "ldrb w5, [x4]"),
            ArmMode::Arm32 => self.emit_word(0xE5D4_5000, "ldrb r5, [r4]"),
        }
        self.emit_add_imm(5, 5, 1)?;
        self.emit_cmp_imm(5, 8);
        self.emit_bcond_label(1, not_wrapped); // ne
        self.emit_imm(5, 0)?;
        self.place_label(not_wrapped);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_0085, "strb w5, [x4]"),
            ArmMode::Arm32 => self.emit_word(0xE5C4_5000, "strb r5, [r4]"),
        }
        self.place_label(advance);
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(scan);
        self.place_label(scan_done);
        Ok(())
    }

    fn emit_print_int(&mut self) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_print_int_arm64(),
            ArmMode::Arm32 => self.emit_print_int_arm32(),
        }
    }

    fn emit_print_int_arm64(&mut self) -> Result<()> {
        self.emit_int_to_string()?; // ptr in 1, len in 2
        self.emit_write()
    }

    fn emit_print_int_arm32(&mut self) -> Result<()> {
        self.emit_int_to_string()?;
        self.emit_write()
    }

    fn emit_int_to_string(&mut self) -> Result<()> {
        // input: x0/r0 = value. output: ptr in 1, len in 2. clobbers 0,3,4,5,6.
        let data_offset = self.data.len();
        self.data.extend_from_slice(&[0; 40]);
        let min_literal_offset = self.data.len();
        let min_literal = match self.mode {
            ArmMode::Arm32 => i32::MIN.to_string(),
            ArmMode::Arm64 => i64::MIN.to_string(),
        };
        self.data.extend_from_slice(min_literal.as_bytes());
        let min_value = match self.mode {
            ArmMode::Arm32 => i32::MIN as i64,
            ArmMode::Arm64 => i64::MIN,
        };
        match self.mode {
            ArmMode::Arm64 => {
                let is_neg = self.new_label();
                let digits = self.new_label();
                let loop_div = self.new_label();
                let done = self.new_label();
                let not_zero = self.new_label();
                let has_digits = self.new_label();
                let no_minus = self.new_label();
                let write_it = self.new_label();
                let min_literal_label = self.new_label();
                let write_it_done = self.new_label();
                // Handle integer minimum before negation; negating it would overflow.
                self.emit_imm(3, min_value)?;
                self.emit_cmp_reg(0, 3);
                self.emit_bcond_label(0, min_literal_label); // eq
                self.emit_adr(6, data_offset + 40); // end
                self.emit_move(5, 6)?;
                self.emit_imm(4, 0)?;
                self.emit_word(0xF100_001F, "cmp x0, #0");
                self.emit_bcond_label(0xB, is_neg);
                self.emit_branch(digits);
                self.place_label(is_neg);
                self.emit_imm(4, 1)?;
                self.emit_word(0xCB00_03E0, "neg x0, x0");
                self.emit_branch(digits);
                self.place_label(digits);
                self.emit_word(0xF100_001F, "cmp x0, #0");
                self.emit_bcond_label(1, not_zero);
                self.emit_word(0xEB06_00BF, "cmp x5, x6");
                self.emit_bcond_label(1, has_digits);
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_imm(2, b'0' as i64)?;
                self.emit_word(0x3900_00A2, "strb w2, [x5]");
                self.emit_branch(has_digits);
                self.place_label(not_zero);
                self.place_label(loop_div);
                self.emit_word(0xF100_001F, "cmp x0, #0");
                self.emit_bcond_label(0, done);
                self.emit_imm(3, 10)?;
                self.emit_word(0x9AC3_0801, "udiv x1, x0, x3");
                self.emit_word(0x9B03_8022, "msub x2, x1, x3, x0");
                self.emit_add_imm(2, 2, b'0' as u32)?;
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_word(0x3900_00A2, "strb w2, [x5]");
                self.emit_word(0xAA01_03E0, "mov x0, x1");
                self.emit_branch(loop_div);
                self.place_label(done);
                self.place_label(has_digits);
                self.emit_word(0xF100_009F, "cmp x4, #0");
                self.emit_bcond_label(0, no_minus);
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_imm(2, b'-' as i64)?;
                self.emit_word(0x3900_00A2, "strb w2, [x5]");
                self.place_label(no_minus);
                self.place_label(write_it);
                // ptr=x5, len=x6-x5
                self.emit_word(0xCB05_00C2, "sub x2, x6, x5");
                self.emit_word(0xAA05_03E1, "mov x1, x5");
                self.emit_branch(write_it_done);
                self.place_label(min_literal_label);
                self.emit_adr(1, min_literal_offset);
                self.emit_imm(2, min_literal.len() as i64)?;
                self.place_label(write_it_done);
            }
            ArmMode::Arm32 => {
                let is_neg = self.new_label();
                let digits = self.new_label();
                let loop_div = self.new_label();
                let done = self.new_label();
                let not_zero = self.new_label();
                let has_digits = self.new_label();
                let no_minus = self.new_label();
                let write_it = self.new_label();
                let min_literal_label = self.new_label();
                let write_it_done = self.new_label();
                self.emit_imm(3, min_value)?;
                self.emit_cmp_reg(0, 3);
                self.emit_bcond_label(0, min_literal_label); // eq
                self.emit_adr(6, data_offset + 40); // end
                self.emit_move(5, 6)?;
                self.emit_imm(4, 0)?;
                self.emit_word(0xE350_0000, "cmp r0, #0");
                self.emit_bcond_label(0xB, is_neg);
                self.emit_branch(digits);
                self.place_label(is_neg);
                self.emit_imm(4, 1)?;
                self.emit_word(0xE260_0000, "rsb r0, r0, #0");
                self.emit_branch(digits);
                self.place_label(digits);
                self.emit_word(0xE350_0000, "cmp r0, #0");
                self.emit_bcond_label(1, not_zero);
                self.emit_word(0xE155_0006, "cmp r5, r6");
                self.emit_bcond_label(1, has_digits);
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_imm(2, b'0' as i64)?;
                self.emit_word(0xE5C5_2000, "strb r2, [r5]");
                self.emit_branch(has_digits);
                self.place_label(not_zero);
                self.place_label(loop_div);
                self.emit_word(0xE350_0000, "cmp r0, #0");
                self.emit_bcond_label(0, done);
                self.emit_imm(3, 10)?;
                self.emit_word(0xE731_F310, "udiv r1, r0, r3");
                self.emit_word(0xE062_0391, "mls r2, r1, r3, r0");
                self.emit_add_imm(2, 2, b'0' as u32)?;
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_word(0xE5C5_2000, "strb r2, [r5]");
                self.emit_word(0xE1A0_0001, "mov r0, r1");
                self.emit_branch(loop_div);
                self.place_label(done);
                self.place_label(has_digits);
                self.emit_word(0xE354_0000, "cmp r4, #0");
                self.emit_bcond_label(0, no_minus);
                self.emit_sub_imm(5, 5, 1)?;
                self.emit_imm(2, b'-' as i64)?;
                self.emit_word(0xE5C5_2000, "strb r2, [r5]");
                self.place_label(no_minus);
                self.place_label(write_it);
                self.emit_word(0xE046_2005, "sub r2, r6, r5");
                self.emit_word(0xE1A0_1005, "mov r1, r5");
                self.emit_branch(write_it_done);
                self.place_label(min_literal_label);
                self.emit_adr(1, min_literal_offset);
                self.emit_imm(2, min_literal.len() as i64)?;
                self.place_label(write_it_done);
            }
        }
        Ok(())
    }

    fn emit_cmp_imm(&mut self, reg: u32, imm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xF100_0000 | (imm << 10) | (reg << 5) | 31,
                format!("cmp x{}, #{}", reg, imm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE350_0000 | (reg << 16) | imm,
                format!("cmp r{}, #{}", reg, imm),
            ),
        }
    }

    fn emit_val(&mut self, source: &Expr, reg: u32) -> Result<()> {
        let source_is_allocated = self.is_allocated_string_expr(source);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let source_ptr_slot = base;
        let source_len_slot = base + 1;
        if source_is_allocated {
            self.temp_cursor += 2;
        }

        self.emit_string_value_to(source, 1, 2)?; // ptr=1, len=2
        if source_is_allocated {
            self.emit_store(1, source_ptr_slot)?;
            self.emit_store(2, source_len_slot)?;
        }
        self.emit_val_regs(reg)?;
        if source_is_allocated {
            self.emit_move(11, reg)?; // preserve numeric result
            self.emit_munmap_slots(source_ptr_slot, source_len_slot)?;
            self.emit_move(reg, 11)?;
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_val_regs(&mut self, reg: u32) -> Result<()> {
        // Native integer VAL on ptr/len already in regs 1/2: optional
        // leading/trailing spaces, optional +/- sign, and one or more decimal
        // digits. Invalid input returns zero. Parsing is bounded by the
        // supplied string length; no NUL terminator is required.
        let leading = self.new_label();
        let check_sign = self.new_label();
        let consume_plus = self.new_label();
        let consume_minus = self.new_label();
        let digits_start = self.new_label();
        let digit = self.new_label();
        let digits_done = self.new_label();
        let trailing = self.new_label();
        let valid = self.new_label();
        let no_neg = self.new_label();
        let invalid = self.new_label();
        let done = self.new_label();
        self.emit_imm(3, 0)?; // scratch byte
        self.emit_imm(4, 0)?; // seen_digits
        self.emit_imm(5, 0)?; // accumulated value
        self.emit_imm(7, 0)?; // negative flag

        self.place_label(leading);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, invalid); // empty / no input
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
            ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
        }
        self.emit_cmp_imm(3, 32); // space
        self.emit_bcond_label(1, check_sign); // ne
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(leading);

        self.place_label(check_sign);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, invalid);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
            ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
        }
        self.emit_cmp_imm(3, 43); // +
        self.emit_bcond_label(0, consume_plus); // eq
        self.emit_cmp_imm(3, 45); // -
        self.emit_bcond_label(0, consume_minus); // eq
        self.emit_branch(digits_start);

        self.place_label(consume_plus);
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(digits_start);

        self.place_label(consume_minus);
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_imm(7, 1)?;
        self.emit_branch(digits_start);

        self.place_label(digits_start);
        self.place_label(digit);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, digits_done); // no more bytes
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
            ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
        }
        self.emit_cmp_imm(3, 48); // '0'
        self.emit_bcond_label(0xB, digits_done); // lt
        self.emit_cmp_imm(3, 57); // '9'
        self.emit_bcond_label(0xC, digits_done); // gt
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xD100_C063, "sub x3, x3, #48"),
            ArmMode::Arm32 => self.emit_word(0xE243_3030, "sub r3, r3, #48"),
        }
        // Checked accumulation: reject overflow instead of wrapping.
        // Accumulate magnitude; negative output may permit one extra
        // (for integer MIN). Compare magnitude with unsigned conditions.
        let max_value = match self.mode {
            ArmMode::Arm32 => i32::MAX as i64,
            ArmMode::Arm64 => i64::MAX,
        };
        let check_positive_overflow = self.new_label();
        let check_negative_overflow = self.new_label();
        let value_checked = self.new_label();
        self.emit_cmp_imm(7, 0); // negative sign?
        self.emit_bcond_label(1, check_negative_overflow); // ne
        self.emit_branch(check_positive_overflow);

        self.place_label(check_positive_overflow);
        let positive_div10 = (max_value as u64 / 10) as i64;
        let positive_mod10 = (max_value as u64 % 10) as u32;
        self.emit_imm(8, positive_div10)?;
        self.emit_cmp_reg(5, 8);
        self.emit_bcond_label(8, invalid); // unsigned hi
        self.emit_bcond_label(1, value_checked); // ne => below boundary
        self.emit_cmp_imm(3, positive_mod10);
        self.emit_bcond_label(8, invalid); // unsigned hi
        self.emit_branch(value_checked);

        self.place_label(check_negative_overflow);
        let negative_limit = max_value as u64 + 1;
        let negative_div10 = (negative_limit / 10) as i64;
        let negative_mod10 = (negative_limit % 10) as u32;
        self.emit_imm(8, negative_div10)?;
        self.emit_cmp_reg(5, 8);
        self.emit_bcond_label(8, invalid); // unsigned hi
        let check_negative_last_digit = self.new_label();
        let _ = check_negative_last_digit; // no separate label needed; equality falls through
                                           // If accumulated == boundary/10, check boundary%10; otherwise proceed.
        self.emit_bcond_label(1, value_checked); // ne => below boundary
        self.emit_cmp_imm(3, negative_mod10);
        self.emit_bcond_label(8, invalid); // unsigned hi
        self.emit_branch(value_checked);

        self.place_label(value_checked);

        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(6, 10)?;
                self.emit_word(0x9B06_7CA5, "mul x5, x5, x6");
                self.emit_word(0x8B03_00A5, "add x5, x5, x3");
            }
            ArmMode::Arm32 => {
                self.emit_imm(6, 10)?;
                self.emit_word(0xE005_0695, "mul r5, r5, r6");
                self.emit_word(0xE085_5003, "add r5, r5, r3");
            }
        }

        self.emit_imm(4, 1)?; // seen_digits
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(digit);

        self.place_label(digits_done);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, invalid); // no digits

        self.place_label(trailing);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, valid); // reached end
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
            ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
        }
        self.emit_cmp_imm(3, 32); // space
        self.emit_bcond_label(1, invalid); // ne
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(trailing);

        self.place_label(valid);
        self.emit_cmp_imm(7, 0);
        self.emit_bcond_label(0, no_neg); // eq
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xCB05_03E5, "neg x5, x5"),
            ArmMode::Arm32 => self.emit_word(0xE265_5000, "rsb r5, r5, #0"),
        }
        self.place_label(no_neg);
        if reg != 5 {
            self.emit_move(reg, 5)?;
        }
        self.emit_branch(done);

        self.place_label(invalid);
        self.emit_imm(reg, 0)?;
        self.place_label(done);
        Ok(())
    }

    fn emit_print_chr(&mut self) -> Result<()> {
        // input: r0/x0 = char code. write 1 byte from reserved data.
        let data_offset = self.data.len();
        self.data.push(0);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_adr(3, data_offset);
                self.emit_word(0x3900_0060, "strb w0, [x3]");
                self.emit_move(1, 3)?; // buf
                self.emit_imm(2, 1)?; // len
            }
            ArmMode::Arm32 => {
                self.emit_adr(3, data_offset);
                self.emit_word(0xE5C3_0000, "strb r0, [r3]");
                self.emit_move(1, 3)?;
                self.emit_imm(2, 1)?;
            }
        }
        self.emit_write()
    }

    fn emit_bcond_label(&mut self, cond: u32, label: usize) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(
                    0x5400_0000 | cond,
                    format!("b.{} L{}", arm64_cond_name(cond), label),
                );
            }
            ArmMode::Arm32 => {
                self.emit_word(
                    0x0A00_0000 | (cond << 28),
                    format!("b{} L{}", arm32_cond_name(cond), label),
                );
            }
        }
        self.fixups.push(Fixup {
            at,
            label,
            kind: FixupKind::Cond(cond),
            reg: 0,
        });
    }

    fn emit_sub_imm(&mut self, dst: u32, src: u32, imm: u32) -> Result<()> {
        if imm > 0xFFF {
            return Err(BasicError::new("ARM compiler: immediate too large"));
        }
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xD100_0000 | (imm << 10) | (src << 5) | dst,
                format!("sub x{}, x{}, #{}", dst, src, imm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE240_0000 | (src << 16) | (dst << 12) | (imm & 0xFFF),
                format!("sub r{}, r{}, #{}", dst, src, imm),
            ),
        }
        Ok(())
    }

    fn emit_call(&mut self, label: usize) {
        let at = self.bytes.len();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x9400_0000, format!("bl L{}", label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::Bl,
                    reg: 0,
                });
            }
            ArmMode::Arm32 => {
                self.emit_word(0xEB00_0000, format!("bl L{}", label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::Bl,
                    reg: 0,
                });
            }
        }
    }

    /// Branch-with-link to the address held in `reg` (genuine
    /// machine-code call for `CALL`/`USR`; the callee follows the
    /// platform calling convention and returns a value in r0/x0).
    fn emit_call_register(&mut self, reg: u32) {
        match self.mode {
            ArmMode::Arm64 => {
                let word = 0xD63F_0000 | (reg << 5);
                self.emit_word(word, format!("blr x{}", reg));
            }
            ArmMode::Arm32 => {
                let word = 0xE12F_FF30 | reg;
                self.emit_word(word, format!("blx r{}", reg));
            }
        }
    }

    /// Evaluates `addr`, calls it as a subroutine, and leaves the
    /// callee's r0/x0 result in r0. The address is staged through a
    /// temp slot so nested calls in the address expression cannot
    /// clobber it, and loaded into r11/x11 for the register branch.
    fn emit_usr_call(&mut self, addr: &Expr) -> Result<()> {
        let base_cursor = self.temp_cursor;
        let slot = self.temp_base + base_cursor;
        self.temp_cursor += 1;
        self.emit_expr(addr, 0)?;
        self.emit_store(0, slot)?;
        self.emit_load(11, slot)?;
        self.temp_cursor = base_cursor;
        self.emit_call_register(11);
        Ok(())
    }

    /// Returns the .data offset of a top-level numeric global slot,
    /// allocating it (zeroed) on first use.
    fn ensure_global_num_slot(&mut self, name: &str) -> Result<usize> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.global_num_slots.get(&key).copied() {
            return Ok(offset);
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size]);
        self.global_num_slots.insert(key, offset);
        Ok(offset)
    }

    /// Allocates the ASM cave (64 KiB of .data) on first use and
    /// points the P% global slot at its base via an address fixup.
    fn ensure_asm_cave(&mut self) -> Result<usize> {
        if let Some(offset) = self.asm_cave_offset {
            return Ok(offset);
        }
        while !self.data.len().is_multiple_of(8) {
            self.data.push(0);
        }
        let offset = self.data.len();
        self.data.resize(offset + 65536, 0);
        self.asm_cave_offset = Some(offset);
        let slot = self.ensure_global_num_slot("P%")?;
        self.data_addr_fixups.push((slot, offset));
        Ok(offset)
    }

    /// Compiles an ASM block: assembles the lines for this mode and
    /// places the bytes where the (optional) address expression
    /// points. The bytes are staged in .data and copied to the
    /// destination with a generated byte loop at runtime, in both
    /// forms. With no address expression the destination is the
    /// current P% value (a 64 KiB .data cave by default, but the
    /// program may have assigned P% first). Afterwards the P%
    /// cell holds dest+len, matching the hosted semantics.
    fn emit_asm(&mut self, addr: Option<&Expr>, lines: &[String]) -> Result<()> {
        let assembled = match self.mode {
            ArmMode::Arm32 => crate::cpu::assemble_arm(lines, 0),
            ArmMode::Arm64 => crate::cpu::assemble_aarch64(lines, 0),
        }
        .map_err(|e| BasicError::new(format!("ARM compiler: {e}")))?;
        let p_slot = if addr.is_none() {
            self.ensure_asm_cave()?;
            self.ensure_global_num_slot("P%")?
        } else {
            self.ensure_global_num_slot("P%")?
        };
        if assembled.is_empty() {
            // Still evaluate the address for error parity.
            if let Some(expr) = addr {
                self.emit_expr(expr, 2)?;
            }
            return Ok(());
        }
        let blob_offset = self.data.len();
        self.data.extend_from_slice(&assembled);
        match addr {
            Some(expr) => self.emit_expr(expr, 2)?, // destination in r2/x2
            None => self.emit_load_private_num(2, p_slot)?,
        }
        self.emit_adr(1, blob_offset); // source in r1/x1
        self.emit_imm(3, assembled.len() as i64)?; // count in r3/x3
        let loop_label = self.new_label();
        self.place_label(loop_label);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x3940_0024, "ldrb w4, [x1]");
                self.emit_word(0x3900_0044, "strb w4, [x2]");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE5D1_4000, "ldrb r4, [r1]");
                self.emit_word(0xE5C2_4000, "strb r4, [r2]");
            }
        }
        self.emit_add_imm(1, 1, 1)?;
        self.emit_add_imm(2, 2, 1)?;
        self.emit_sub_imm(3, 3, 1)?;
        self.emit_cmp_imm(3, 0);
        self.emit_bcond_label(1, loop_label); // ne
                                              // r2 now holds dest+len: publish it in P%, as the hosted
                                              // interpreter does for both ASM forms.
        self.emit_store_private_num(2, p_slot)?;
        Ok(())
    }

    fn string_fn_key(name: &str) -> String {
        let upper = name.to_ascii_uppercase();
        upper.strip_prefix("FN").unwrap_or(&upper).replace('.', "_")
    }

    fn is_string_fn(&self, name: &str) -> bool {
        let key = Self::string_fn_key(name);
        key.ends_with('$') && self.functions.contains_key(&key)
    }

    fn is_string_expr(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Str(_))
            || matches!(expr, Expr::Var(n) if n.ends_with('$'))
            || matches!(expr, Expr::Call(name, _) if self.is_string_fn(name))
            || matches!(
                expr,
                Expr::Call(name, args)
                    if name.ends_with('$')
                        && self.arrays.contains_key(&name.to_ascii_uppercase())
                        && (args.len() == 1 || args.len() == 2)
            )
            || matches!(
                expr,
                Expr::Binary(BinOp::Add, left, right)
                    if self.is_string_expr(left) || self.is_string_expr(right)
            )
            || matches!(expr, Expr::Call(name, args) if name.eq_ignore_ascii_case("STR$") && args.len() == 1)
            || matches!(expr, Expr::Call(name, args) if name.eq_ignore_ascii_case("CHR$") && args.len() == 1)
            || matches!(expr, Expr::Call(name, args) if name.eq_ignore_ascii_case("STRING$") && args.len() == 2)
            || matches!(
                expr,
                Expr::Call(name, args)
                    if (name.eq_ignore_ascii_case("LEFT$") && args.len() == 2)
                        || (name.eq_ignore_ascii_case("RIGHT$") && args.len() == 2)
                        || (name.eq_ignore_ascii_case("MID$")
                            && (args.len() == 2 || args.len() == 3))
            )
    }

    fn is_allocated_string_expr(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Call(name, _) if self.is_allocated_string_fn(name))
            || matches!(
                expr,
                Expr::Binary(BinOp::Add, left, right)
                    if self.is_string_expr(left) || self.is_string_expr(right)
            )
            || matches!(
                expr,
                Expr::Call(name, args)
                    if name.eq_ignore_ascii_case("STRING$") && args.len() == 2
            )
            || matches!(
                expr,
                Expr::Call(name, args)
                    if (name.eq_ignore_ascii_case("LEFT$")
                        && args.len() == 2
                        && self.is_allocated_string_expr(&args[0]))
                        || (name.eq_ignore_ascii_case("RIGHT$")
                            && args.len() == 2
                            && self.is_allocated_string_expr(&args[0]))
                        || (name.eq_ignore_ascii_case("MID$")
                            && (args.len() == 2 || args.len() == 3)
                            && self.is_allocated_string_expr(&args[0]))
            )
    }

    fn is_allocated_string_fn(&self, name: &str) -> bool {
        let key = Self::string_fn_key(name);
        key.ends_with('$') && self.allocated_string_fns.contains(&key)
    }

    fn emit_cmp_reg(&mut self, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xEB00_001F | (rm << 16) | (rn << 5),
                format!("cmp x{}, x{}", rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE150_0000 | (rn << 16) | rm,
                format!("cmp r{}, r{}", rn, rm),
            ),
        }
    }

    fn emit_sub_regs(&mut self, dst: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xCB00_0000 | (rm << 16) | (rn << 5) | dst,
                format!("sub x{}, x{}, x{}", dst, rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE040_0000 | (rn << 16) | (dst << 12) | rm,
                format!("sub r{}, r{}, r{}", dst, rn, rm),
            ),
        }
    }

    fn emit_string_value(&mut self, expr: &Expr) -> Result<()> {
        self.emit_string_value_to(expr, 1, 2)
    }

    fn emit_concat(&mut self, left: &Expr, right: &Expr) -> Result<()> {
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let left_ptr_slot = base;
        let left_len_slot = base + 1;
        let right_ptr_slot = base + 2;
        let right_len_slot = base + 3;
        let total_len_slot = base + 4;
        self.temp_cursor += 5;

        self.emit_string_value_to(left, 1, 2)?;
        self.emit_store(1, left_ptr_slot)?;
        self.emit_store(2, left_len_slot)?;
        self.emit_string_value_to(right, 1, 2)?;
        self.emit_store(1, right_ptr_slot)?;
        self.emit_store(2, right_len_slot)?;

        // total output length in scratch reg6, preserved on stack
        self.emit_load(6, left_len_slot)?;
        self.emit_load(7, right_len_slot)?;
        self.emit_add_regs(6, 6, 7);
        self.emit_store(6, total_len_slot)?;

        let alloc_done = self.new_label();
        let empty_done = self.new_label();
        self.emit_cmp_imm(6, 0);
        self.emit_bcond_label(0, empty_done); // eq: empty output
                                              // Allocate output_len bytes: static arena on baremetal, else mmap.
        if self.baremetal {
            self.emit_bump_alloc(6)?;
        } else {
            self.emit_imm(0, 0)?; // address hint
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_load(1, total_len_slot)?; // length
                    self.emit_imm(2, 3)?; // PROT_READ | PROT_WRITE
                    self.emit_imm(3, 0x22)?; // MAP_PRIVATE | MAP_ANONYMOUS
                    self.emit_imm(4, -1)?;
                    self.emit_imm(5, 0)?; // offset
                    self.emit_imm(8, 222)?; // __NR_mmap
                    self.emit_word(0xD400_0001, "svc #0");
                }
                ArmMode::Arm32 => {
                    self.emit_load(1, total_len_slot)?; // length
                    self.emit_imm(2, 3)?; // PROT_READ | PROT_WRITE
                    self.emit_imm(3, 0x22)?; // MAP_PRIVATE | MAP_ANONYMOUS
                    self.emit_imm(4, -1)?;
                    self.emit_imm(5, 0)?; // page offset
                    self.emit_imm(7, 192)?; // __NR_mmap2
                    self.emit_word(0xEF00_0000, "svc #0");
                }
            }
        }
        self.emit_move(1, 0)?; // output ptr
        self.emit_branch(alloc_done);
        self.place_label(empty_done);
        let empty_offset = self.data.len();
        self.data.push(0);
        self.emit_adr(1, empty_offset);
        self.place_label(alloc_done);

        // output ptr remains in reg1; copy destination is reg6.
        self.emit_move(6, 1)?;
        // copy left bytes
        self.emit_load(3, left_ptr_slot)?;
        self.emit_load(4, left_len_slot)?;
        let left_copy = self.new_label();
        let left_done = self.new_label();
        self.place_label(left_copy);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, left_done);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x3940_0067, "ldrb w7, [x3]");
                self.emit_word(0x3900_00C7, "strb w7, [x6]");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE5D3_7000, "ldrb r7, [r3]");
                self.emit_word(0xE5C6_7000, "strb r7, [r6]");
            }
        }
        self.emit_add_imm(3, 3, 1)?;
        self.emit_add_imm(6, 6, 1)?;
        self.emit_sub_imm(4, 4, 1)?;
        self.emit_branch(left_copy);
        self.place_label(left_done);
        if self.is_allocated_string_expr(left) {
            self.emit_move(11, 1)?; // preserve output ptr
            self.emit_munmap_slots(left_ptr_slot, left_len_slot)?;
            self.emit_move(1, 11)?;
        }

        // copy right bytes after left in output buffer
        self.emit_load(3, right_ptr_slot)?;
        self.emit_load(4, right_len_slot)?;
        let right_copy = self.new_label();
        let right_done = self.new_label();
        self.place_label(right_copy);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, right_done);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x3940_0067, "ldrb w7, [x3]");
                self.emit_word(0x3900_00C7, "strb w7, [x6]");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE5D3_7000, "ldrb r7, [r3]");
                self.emit_word(0xE5C6_7000, "strb r7, [r6]");
            }
        }
        self.emit_add_imm(3, 3, 1)?;
        self.emit_add_imm(6, 6, 1)?;
        self.emit_sub_imm(4, 4, 1)?;
        self.emit_branch(right_copy);
        self.place_label(right_done);
        if self.is_allocated_string_expr(right) {
            self.emit_move(11, 1)?; // preserve output ptr
            self.emit_munmap_slots(right_ptr_slot, right_len_slot)?;
            self.emit_move(1, 11)?;
        }

        self.emit_load(2, total_len_slot)?; // output len
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_slice(&mut self, name: &str, args: &[Expr]) -> Result<()> {
        let source = &args[0];
        let numeric_args = &args[1..];
        let source_is_allocated = self.is_allocated_string_expr(source);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let src_ptr_slot = base;
        let src_len_slot = base + 1;
        let numeric_base = base + 2;
        self.temp_cursor += 2 + numeric_args.len();

        self.emit_string_value_to(source, 1, 2)?;
        self.emit_store(1, src_ptr_slot)?;
        self.emit_store(2, src_len_slot)?;
        for (index, arg) in numeric_args.iter().enumerate() {
            self.emit_expr(arg, 0)?;
            self.emit_store(0, numeric_base + index)?;
        }

        self.emit_load(8, src_ptr_slot)?; // source ptr
        self.emit_load(9, src_len_slot)?; // source len
        let upper = name.to_ascii_uppercase();
        if upper == "LEFT$" {
            self.emit_load(3, numeric_base)?; // requested count
            let clamp_zero = self.new_label();
            let clamp_len = self.new_label();
            let done = self.new_label();
            self.emit_move(1, 8)?; // output ptr
            self.emit_cmp_imm(3, 0);
            self.emit_bcond_label(0xB, clamp_zero); // lt
            self.emit_cmp_reg(3, 9); // count > source len?
            self.emit_bcond_label(0xC, clamp_len); // gt
            self.emit_move(2, 3)?; // output len = count
            self.emit_branch(done);
            self.place_label(clamp_zero);
            self.emit_imm(3, 0)?;
            self.emit_move(2, 3)?;
            self.emit_branch(done);
            self.place_label(clamp_len);
            self.emit_move(3, 9)?;
            self.emit_move(2, 3)?;
            self.place_label(done);
        } else if upper == "RIGHT$" {
            self.emit_load(3, numeric_base)?; // requested count
            let clamp_zero = self.new_label();
            let clamp_len = self.new_label();
            let done = self.new_label();
            self.emit_cmp_imm(3, 0);
            self.emit_bcond_label(0xB, clamp_zero); // lt
            self.emit_cmp_reg(3, 9); // count > source len?
            self.emit_bcond_label(0xC, clamp_len); // gt
            self.emit_branch(done);
            self.place_label(clamp_zero);
            self.emit_imm(3, 0)?;
            self.emit_branch(done);
            self.place_label(clamp_len);
            self.emit_move(3, 9)?;
            self.place_label(done);
            self.emit_move(2, 3)?; // output len
            self.emit_sub_regs(4, 9, 2); // source len - output len
            self.emit_add_regs(1, 8, 4); // output ptr
        } else if upper == "MID$" {
            self.emit_load(3, numeric_base)?; // 1-based start
            let clamp_start = self.new_label();
            let begin_clamped = self.new_label();
            let begin_ok = self.new_label();
            let clamp_len_zero = self.new_label();
            let clamp_len_max = self.new_label();
            let len_done = self.new_label();

            self.emit_cmp_imm(3, 1);
            self.emit_bcond_label(0xB, clamp_start); // lt
            self.emit_branch(begin_clamped);
            self.place_label(clamp_start);
            self.emit_imm(3, 1)?;
            self.place_label(begin_clamped);
            self.emit_sub_imm(4, 3, 1)?; // zero-based begin
            self.emit_cmp_reg(4, 9); // begin > source len?
            self.emit_bcond_label(0xD, begin_ok); // le
            self.emit_move(4, 9)?;
            self.place_label(begin_ok);
            self.emit_sub_regs(5, 9, 4); // remaining = source len - begin
            self.emit_add_regs(1, 8, 4); // output ptr
            if numeric_args.len() == 2 {
                self.emit_load(6, numeric_base + 1)?; // requested output len
                self.emit_cmp_imm(6, 0);
                self.emit_bcond_label(0xB, clamp_len_zero); // lt
                self.emit_cmp_reg(6, 5); // requested len > remaining?
                self.emit_bcond_label(0xC, clamp_len_max); // gt
                self.emit_branch(len_done);
                self.place_label(clamp_len_zero);
                self.emit_imm(6, 0)?;
                self.emit_branch(len_done);
                self.place_label(clamp_len_max);
                self.emit_move(6, 5)?;
                self.place_label(len_done);
                self.emit_move(2, 6)?;
            } else {
                self.emit_move(2, 5)?;
            }
        } else {
            return Err(BasicError::new("ARM compiler: bad string slice"));
        }

        if source_is_allocated {
            // Slices normally return views. When source output is temporary,
            // copy selected bytes to an independently owned output and release source.
            let empty_done = self.new_label();
            let copy = self.new_label();
            let copy_done = self.new_label();
            let valid_done = self.new_label();
            let empty_offset = self.data.len();
            self.data.push(0);

            self.emit_move(10, 1)?; // original output-view ptr
            self.emit_move(11, 2)?; // output len
            self.emit_cmp_imm(11, 0);
            self.emit_bcond_label(0, empty_done); // eq
                                                  // allocate independent output
            if self.baremetal {
                self.emit_bump_alloc(11)?;
            } else {
                self.emit_imm(0, 0)?;
                self.emit_move(1, 11)?;
                match self.mode {
                    ArmMode::Arm64 => {
                        self.emit_imm(2, 3)?;
                        self.emit_imm(3, 0x22)?;
                        self.emit_imm(4, -1)?;
                        self.emit_imm(5, 0)?;
                        self.emit_imm(8, 222)?;
                        self.emit_word(0xD400_0001, "svc #0");
                    }
                    ArmMode::Arm32 => {
                        self.emit_imm(2, 3)?;
                        self.emit_imm(3, 0x22)?;
                        self.emit_imm(4, -1)?;
                        self.emit_imm(5, 0)?;
                        self.emit_imm(7, 192)?;
                        self.emit_word(0xEF00_0000, "svc #0");
                    }
                }
            }
            self.emit_move(1, 0)?; // new output ptr
            self.emit_move(2, 11)?; // output len
            self.emit_move(3, 10)?; // source view ptr
            self.emit_move(4, 11)?; // remaining
            self.emit_move(5, 1)?; // dest
            self.place_label(copy);
            self.emit_cmp_imm(4, 0);
            self.emit_bcond_label(0, copy_done);
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_word(0x3940_0066, "ldrb w6, [x3]");
                    self.emit_word(0x3900_00A6, "strb w6, [x5]");
                }
                ArmMode::Arm32 => {
                    self.emit_word(0xE5D3_6000, "ldrb r6, [r3]");
                    self.emit_word(0xE5C5_6000, "strb r6, [r5]");
                }
            }
            self.emit_add_imm(3, 3, 1)?;
            self.emit_add_imm(5, 5, 1)?;
            self.emit_sub_imm(4, 4, 1)?;
            self.emit_branch(copy);
            self.place_label(copy_done);
            self.emit_branch(valid_done);

            self.place_label(empty_done);
            self.emit_adr(1, empty_offset);
            self.emit_imm(2, 0)?;
            self.place_label(valid_done);

            // release allocated source after selected bytes have been read/copied.
            let output_ptr_saved = self.new_label(); // no stack; use reg11 for ptr if len0?
            let _ = output_ptr_saved;
            // preserve output ptr in scratch; output len remains in reg2
            let output_ptr_reg = 12u32;
            self.emit_move(output_ptr_reg, 1)?;
            self.emit_munmap_slots(src_ptr_slot, src_len_slot)?; // would clobber output reg1; restore
                                                                 // emit_munmap_slots uses reg1; preserve output ptr in reg12.
                                                                 // (reg12 is not used by emit_munmap_slots.)
                                                                 // restore output ptr
            self.emit_move(1, output_ptr_reg)?;
            // output len in reg2 was not modified by emit_munmap_slots
        }

        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_string_repeat(&mut self, args: &[Expr]) -> Result<()> {
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let n_slot = base;
        let source_ptr_slot = base + 1;
        let source_len_slot = base + 2;
        let source_is_string = self.is_string_expr(&args[1]);
        let source_is_allocated = self.is_allocated_string_expr(&args[1]);
        self.temp_cursor += if source_is_string { 3 } else { 1 };

        let source_offset = self.data.len();
        self.data.push(0); // selected source byte
        let empty_offset = self.data.len();
        self.data.push(0); // empty output target
        let invalid = self.new_label();

        // repeat count
        self.emit_expr(&args[0], 0)?;
        self.emit_store(0, n_slot)?;
        self.emit_load(4, n_slot)?;
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0xB, invalid); // lt
        self.emit_bcond_label(0, invalid); // eq

        if source_is_string {
            self.emit_string_value_to(&args[1], 1, 2)?;
            self.emit_store(1, source_ptr_slot)?;
            self.emit_store(2, source_len_slot)?;
            self.emit_cmp_imm(2, 0);
            self.emit_bcond_label(0, invalid); // empty source
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3940_0023, "ldrb w3, [x1]"),
                ArmMode::Arm32 => self.emit_word(0xE5D1_3000, "ldrb r3, [r1]"),
            }
            if source_is_allocated {
                self.emit_munmap_slots(source_ptr_slot, source_len_slot)?;
            }
        } else {
            self.emit_expr(&args[1], 0)?;
        }

        // selected byte -> reserved source byte. Numeric values truncate to low byte.
        self.emit_adr(6, source_offset);
        match self.mode {
            ArmMode::Arm64 => {
                if source_is_string {
                    self.emit_word(0x3900_00C3, "strb w3, [x6]");
                } else {
                    self.emit_word(0x3900_00C0, "strb w0, [x6]");
                }
            }
            ArmMode::Arm32 => {
                if source_is_string {
                    self.emit_word(0xE5C6_3000, "strb r3, [r6]");
                } else {
                    self.emit_word(0xE5C6_0000, "strb r0, [r6]");
                }
            }
        }

        let valid_done = self.new_label();
        if self.baremetal {
            self.emit_load(3, n_slot)?;
            self.emit_bump_alloc(3)?;
        } else {
            self.emit_imm(0, 0)?; // mmap address hint
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_load(1, n_slot)?; // output length
                    self.emit_imm(2, 3)?;
                    self.emit_imm(3, 0x22)?;
                    self.emit_imm(4, -1)?;
                    self.emit_imm(5, 0)?;
                    self.emit_imm(8, 222)?;
                    self.emit_word(0xD400_0001, "svc #0");
                }
                ArmMode::Arm32 => {
                    self.emit_load(1, n_slot)?;
                    self.emit_imm(2, 3)?;
                    self.emit_imm(3, 0x22)?;
                    self.emit_imm(4, -1)?;
                    self.emit_imm(5, 0)?;
                    self.emit_imm(7, 192)?;
                    self.emit_word(0xEF00_0000, "svc #0");
                }
            }
        }
        self.emit_move(1, 0)?; // output ptr
        self.emit_load(2, n_slot)?; // output len
        self.emit_move(5, 1)?; // destination
        self.emit_load(4, n_slot)?; // remaining

        // reserved source byte
        self.emit_adr(6, source_offset);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_00C3, "ldrb w3, [x6]"),
            ArmMode::Arm32 => self.emit_word(0xE5D6_3000, "ldrb r3, [r6]"),
        }

        let copy = self.new_label();
        let copy_done = self.new_label();
        self.place_label(copy);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, copy_done);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_00A3, "strb w3, [x5]"),
            ArmMode::Arm32 => self.emit_word(0xE5C5_3000, "strb r3, [r5]"),
        }
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(4, 4, 1)?;
        self.emit_branch(copy);
        self.place_label(copy_done);
        self.emit_branch(valid_done);

        self.place_label(invalid);
        self.emit_adr(1, empty_offset);
        self.emit_imm(2, 0)?;
        self.place_label(valid_done);

        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_instr(&mut self, args: &[Expr], reg: u32) -> Result<()> {
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let hay_ptr_slot = base;
        let hay_len_slot = base + 1;
        let needle_ptr_slot = base + 2;
        let needle_len_slot = base + 3;
        let start_slot = base + 4;
        let hay_is_allocated = self.is_allocated_string_expr(&args[0]);
        let needle_is_allocated = self.is_allocated_string_expr(&args[1]);
        self.temp_cursor += 5;

        self.emit_string_value_to(&args[0], 1, 2)?;
        self.emit_store(1, hay_ptr_slot)?;
        self.emit_store(2, hay_len_slot)?;
        self.emit_string_value_to(&args[1], 1, 2)?;
        self.emit_store(1, needle_ptr_slot)?;
        self.emit_store(2, needle_len_slot)?;
        if args.len() == 3 {
            self.emit_expr(&args[2], 0)?;
            self.emit_store(0, start_slot)?;
        }

        let outer = self.new_label();
        let inner = self.new_label();
        let no_match = self.new_label();
        let match_found = self.new_label();
        let invalid = self.new_label();
        let done = self.new_label();
        let clamp_start = self.new_label();
        let begin_ready = self.new_label();

        // regs: 1 hay ptr, 2 hay len reused as remaining? use 4 hay len.
        self.emit_load(1, hay_ptr_slot)?; // hay start ptr
        self.emit_load(4, hay_len_slot)?; // hay len
        self.emit_load(3, needle_ptr_slot)?; // needle ptr
        self.emit_load(5, needle_len_slot)?; // needle len
        let needle_ptr_reg = 3u32;
        let hay_ptr_reg = 1u32;
        let hay_len_reg = 4u32;
        let needle_len_reg = 5u32;
        let i_reg = 7u32;
        let j_reg = 8u32;
        let addr_reg = 10u32;
        let byte_reg = 11u32;
        let byte2_reg = 2u32; // reuse len reg after source loaded
                              // i = clamped start -1
        if args.len() == 3 {
            self.emit_load(6, start_slot)?;
            self.emit_cmp_imm(6, 1);
            self.emit_bcond_label(0xB, clamp_start); // lt
            self.emit_branch(begin_ready);
            self.place_label(clamp_start);
            self.emit_imm(6, 1)?;
            self.place_label(begin_ready);
            self.emit_sub_imm(7, 6, 1)?;
        } else {
            self.emit_imm(7, 0)?;
        }

        self.place_label(outer);
        self.emit_cmp_imm(needle_len_reg, 0);
        self.emit_bcond_label(0, invalid); // empty needle
                                           // if i > hay_len - needle_len -> no match
        self.emit_move(6, hay_len_reg)?;
        self.emit_sub_regs(6, 6, needle_len_reg);
        self.emit_cmp_reg(i_reg, 6);
        self.emit_bcond_label(0xC, invalid); // i > max_start
        self.emit_imm(j_reg, 0)?;

        self.place_label(inner);
        self.emit_cmp_reg(j_reg, needle_len_reg);
        self.emit_bcond_label(0, match_found); // all bytes matched
                                               // address hay_start + i + j; load byte
        self.emit_move(addr_reg, hay_ptr_reg)?;
        self.emit_add_regs(addr_reg, addr_reg, i_reg);
        self.emit_add_regs(addr_reg, addr_reg, j_reg);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_014B, "ldrb w11, [x10]"),
            ArmMode::Arm32 => self.emit_word(0xE5DA_B000, "ldrb r11, [r10]"),
        }
        // address needle + j; load byte into reg2 (len no longer needed)
        self.emit_move(addr_reg, needle_ptr_reg)?;
        self.emit_add_regs(addr_reg, addr_reg, j_reg);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0142, "ldrb w2, [x10]"),
            ArmMode::Arm32 => self.emit_word(0xE5DA_2000, "ldrb r2, [r10]"),
        }
        self.emit_cmp_reg(byte_reg, byte2_reg);
        self.emit_bcond_label(1, no_match); // ne
        self.emit_add_imm(j_reg, j_reg, 1)?;
        self.emit_branch(inner);

        self.place_label(no_match);
        self.emit_add_imm(i_reg, i_reg, 1)?;
        self.emit_branch(outer);

        self.place_label(match_found);
        self.emit_add_imm(reg, i_reg, 1)?;
        self.emit_branch(done);
        self.place_label(invalid);
        self.emit_imm(reg, 0)?;
        self.place_label(done);

        if hay_is_allocated || needle_is_allocated {
            self.emit_move(11, reg)?; // preserve result across munmap
            if hay_is_allocated {
                self.emit_munmap_slots(hay_ptr_slot, hay_len_slot)?;
            }
            if needle_is_allocated {
                self.emit_munmap_slots(needle_ptr_slot, needle_len_slot)?;
            }
            self.emit_move(reg, 11)?;
        }

        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_string_value_to(&mut self, expr: &Expr, ptr_reg: u32, len_reg: u32) -> Result<()> {
        match expr {
            Expr::Str(text) => {
                let offset = self.data.len();
                self.data.extend_from_slice(text.as_bytes());
                self.emit_adr(ptr_reg, offset);
                self.emit_imm(len_reg, text.len() as i64)?;
                Ok(())
            }
            Expr::Var(name) if name.ends_with('$') => {
                self.emit_load_string_var_pair(name, ptr_reg, len_reg)?;
                Ok(())
            }
            Expr::Call(name, args)
                if (name.eq_ignore_ascii_case("LEFT$") && args.len() == 2)
                    || (name.eq_ignore_ascii_case("RIGHT$") && args.len() == 2)
                    || (name.eq_ignore_ascii_case("MID$")
                        && (args.len() == 2 || args.len() == 3)) =>
            {
                self.emit_slice(name, args)?;
                if ptr_reg != 1 {
                    self.emit_move(ptr_reg, 1)?;
                }
                if len_reg != 2 {
                    self.emit_move(len_reg, 2)?;
                }
                Ok(())
            }
            Expr::Call(name, args)
                if name.ends_with('$') && self.arrays.contains_key(&name.to_ascii_uppercase()) =>
            {
                self.emit_array_load_string(name, args, ptr_reg, len_reg)?;
                Ok(())
            }
            Expr::Call(name, args) if self.is_string_fn(name) => {
                let key = Self::string_fn_key(name);
                let Some(label) = self.functions.get(&key).copied() else {
                    return Err(BasicError::new(format!(
                        "ARM compiler: unsupported call {name}"
                    )));
                };
                let max = if self.mode == ArmMode::Arm32 { 4 } else { 8 };
                // Callee returns ptr/len in regs1/2; no extra output-pointer argument.
                if args.len() > max {
                    return Err(BasicError::new("ARM compiler: too many call arguments"));
                }
                let allocated_inputs = self.emit_call_args(args)?;
                self.emit_call(label);
                if !allocated_inputs.is_empty() {
                    // Preserve string FN result ptr/len across input reclamation.
                    self.emit_move(10, 1)?;
                    self.emit_move(11, 2)?;
                    self.emit_reclaim_call_args(allocated_inputs)?;
                    self.emit_move(1, 10)?;
                    self.emit_move(2, 11)?;
                }
                if ptr_reg != 1 {
                    self.emit_move(ptr_reg, 1)?;
                }
                if len_reg != 2 {
                    self.emit_move(len_reg, 2)?;
                }
                Ok(())
            }
            Expr::Binary(BinOp::Add, left, right)
                if self.is_string_expr(left) || self.is_string_expr(right) =>
            {
                self.emit_concat(left, right)?;
                if ptr_reg != 1 {
                    self.emit_move(ptr_reg, 1)?;
                }
                if len_reg != 2 {
                    self.emit_move(len_reg, 2)?;
                }
                Ok(())
            }
            Expr::Call(name, args) if name.eq_ignore_ascii_case("STRING$") && args.len() == 2 => {
                self.emit_string_repeat(args)?;
                // emit_string_repeat returns ptr/len in regs1/2
                if ptr_reg != 1 {
                    self.emit_move(ptr_reg, 1)?;
                }
                if len_reg != 2 {
                    self.emit_move(len_reg, 2)?;
                }
                Ok(())
            }
            Expr::Call(name, args) if name.eq_ignore_ascii_case("CHR$") && args.len() == 1 => {
                self.emit_expr(&args[0], 0)?;
                let data_offset = self.data.len();
                self.data.push(0);
                match self.mode {
                    ArmMode::Arm64 => {
                        self.emit_adr(3, data_offset);
                        self.emit_word(0x3900_0060, "strb w0, [x3]");
                    }
                    ArmMode::Arm32 => {
                        self.emit_adr(3, data_offset);
                        self.emit_word(0xE5C3_0000, "strb r0, [r3]");
                    }
                }
                if ptr_reg != 3 {
                    self.emit_move(ptr_reg, 3)?;
                }
                self.emit_imm(len_reg, 1)?;
                Ok(())
            }
            Expr::Call(name, args) if name.eq_ignore_ascii_case("STR$") && args.len() == 1 => {
                self.emit_expr(&args[0], 0)?;
                self.emit_int_to_string()?; // ptr in 1, len in 2
                if ptr_reg != 1 {
                    self.emit_move(ptr_reg, 1)?;
                }
                if len_reg != 2 {
                    self.emit_move(len_reg, 2)?;
                }
                Ok(())
            }
            _ => Err(BasicError::new(
                "ARM compiler: unsupported string expression",
            )),
        }
    }

    fn emit_string_compare_branch(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        label: usize,
        branch_if_true: bool,
    ) -> Result<()> {
        if !matches!(op, BinOp::Eq | BinOp::Ne) {
            return Err(BasicError::new("ARM compiler: only string = <> supported"));
        }
        let left_is_allocated = self.is_allocated_string_expr(left);
        let right_is_allocated = self.is_allocated_string_expr(right);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let scan_left_ptr_slot = base;
        let scan_left_len_slot = base + 1;
        let left_ptr_slot = base + 2;
        let left_len_slot = base + 3;
        let right_ptr_slot = base + 4;
        let right_len_slot = base + 5;
        self.temp_cursor += 2;
        if left_is_allocated || right_is_allocated {
            self.temp_cursor += 4;
        }

        // load left to 1/2, save to 8/9; load right to 1/2 => compare (8,9) vs (1,2)
        self.emit_string_value(left)?;
        if left_is_allocated {
            self.emit_store(1, left_ptr_slot)?;
            self.emit_store(2, left_len_slot)?;
        }
        self.emit_move(8, 1)?; // left ptr
        self.emit_move(9, 2)?; // left len
        self.emit_store(8, scan_left_ptr_slot)?;
        self.emit_store(9, scan_left_len_slot)?;
        self.emit_string_value(right)?; // right in 1,2
        if right_is_allocated {
            self.emit_store(1, right_ptr_slot)?;
            self.emit_store(2, right_len_slot)?;
        }
        self.emit_load(8, scan_left_ptr_slot)?;
        self.emit_load(9, scan_left_len_slot)?;
        let len_ne = self.new_label();
        let loop_lbl = self.new_label();
        let eq_lbl = self.new_label();
        let done_lbl = self.new_label();
        // if lengths differ -> not equal
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xEB02_013F, "cmp x9, x2"),
            ArmMode::Arm32 => self.emit_word(0xE159_0002, "cmp r9, r2"),
        }
        self.emit_bcond_label(1, len_ne); // ne
                                          // compare bytes
        self.place_label(loop_lbl);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0xF100_013F, "cmp x9, #0");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE359_0000, "cmp r9, #0");
            }
        }
        self.emit_bcond_label(0, eq_lbl); // eq -> all matched
                                          // load bytes
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x3840_1506, "ldrb w6, [x8], #1");
                self.emit_word(0x3840_1427, "ldrb w7, [x1], #1");
                self.emit_word(0x6B07_00DF, "cmp w6, w7");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE4D8_6001, "ldrb r6, [r8], #1");
                self.emit_word(0xE4D1_7001, "ldrb r7, [r1], #1");
                self.emit_word(0xE156_0007, "cmp r6, r7");
            }
        }
        self.emit_bcond_label(1, len_ne); // ne
                                          // dec len and loop
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_branch(loop_lbl);
        self.place_label(eq_lbl);
        // equal: if op==Eq and branch_if_true -> branch label; if op==Ne and !branch_if_true -> branch label
        let want_eq = (matches!(op, BinOp::Eq) && branch_if_true)
            || (matches!(op, BinOp::Ne) && !branch_if_true);
        self.emit_reclaim_compare_sources(
            left_is_allocated,
            right_is_allocated,
            left_ptr_slot,
            left_len_slot,
            right_ptr_slot,
            right_len_slot,
        )?;
        if want_eq {
            self.emit_branch(label);
        }
        self.emit_branch(done_lbl);
        self.place_label(len_ne);
        let want_ne = (matches!(op, BinOp::Ne) && branch_if_true)
            || (matches!(op, BinOp::Eq) && !branch_if_true);
        self.emit_reclaim_compare_sources(
            left_is_allocated,
            right_is_allocated,
            left_ptr_slot,
            left_len_slot,
            right_ptr_slot,
            right_len_slot,
        )?;
        if want_ne {
            self.emit_branch(label);
        }
        self.place_label(done_lbl);
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_string_order_compare_branch(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        label: usize,
        branch_if_true: bool,
    ) -> Result<()> {
        if !matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            return Err(BasicError::new("ARM compiler: bad string ordering"));
        }
        let left_is_allocated = self.is_allocated_string_expr(left);
        let right_is_allocated = self.is_allocated_string_expr(right);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let left_scan_ptr_slot = base;
        let left_scan_len_slot = base + 1;
        let right_scan_ptr_slot = base + 2;
        let right_scan_len_slot = base + 3;
        let left_cleanup_ptr_slot = base + 4;
        let left_cleanup_len_slot = base + 5;
        let right_cleanup_ptr_slot = base + 6;
        let right_cleanup_len_slot = base + 7;
        self.temp_cursor += 4;
        if left_is_allocated || right_is_allocated {
            self.temp_cursor += 4;
        }

        // scan left/right ptr+len; preserve across nested expression evaluation.
        self.emit_string_value(left)?;
        if left_is_allocated {
            self.emit_store(1, left_cleanup_ptr_slot)?;
            self.emit_store(2, left_cleanup_len_slot)?;
        }
        self.emit_move(8, 1)?;
        self.emit_move(9, 2)?;
        self.emit_store(8, left_scan_ptr_slot)?;
        self.emit_store(9, left_scan_len_slot)?;
        self.emit_string_value(right)?;
        if right_is_allocated {
            self.emit_store(1, right_cleanup_ptr_slot)?;
            self.emit_store(2, right_cleanup_len_slot)?;
        }
        self.emit_store(1, right_scan_ptr_slot)?;
        self.emit_store(2, right_scan_len_slot)?;

        let scan = self.new_label();
        let byte_diff = self.new_label();
        let length_decision = self.new_label();
        let done = self.new_label();
        let min_ready = self.new_label();

        // restore scan regs and set reg3=min(left_len,right_len), reg4=i=0
        self.emit_load(8, left_scan_ptr_slot)?;
        self.emit_load(9, left_scan_len_slot)?;
        self.emit_load(1, right_scan_ptr_slot)?;
        self.emit_load(2, right_scan_len_slot)?;
        self.emit_move(3, 9)?; // min = left len
        self.emit_cmp_reg(9, 2); // left len < right len?
        self.emit_bcond_label(0xD, min_ready); // le => left min
        self.emit_move(3, 2)?; // right shorter
        self.place_label(min_ready);
        self.emit_imm(4, 0)?;

        self.place_label(scan);
        self.emit_cmp_reg(4, 3); // common-prefix scan complete?
        self.emit_bcond_label(0, length_decision); // eq
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_move(6, 8)?;
                self.emit_add_regs(6, 6, 4);
                self.emit_word(0x3940_00C5, "ldrb w5, [x6]");
                self.emit_move(6, 1)?;
                self.emit_add_regs(6, 6, 4);
                self.emit_word(0x3940_00C7, "ldrb w7, [x6]");
                self.emit_word(0x6B07_00BF, "cmp w5, w7");
            }
            ArmMode::Arm32 => {
                self.emit_move(6, 8)?;
                self.emit_add_regs(6, 6, 4);
                self.emit_word(0xE5D6_5000, "ldrb r5, [r6]");
                self.emit_move(6, 1)?;
                self.emit_add_regs(6, 6, 4);
                self.emit_word(0xE5D6_7000, "ldrb r7, [r6]");
                self.emit_word(0xE155_0007, "cmp r5, r7");
            }
        }
        self.emit_bcond_label(1, byte_diff); // ne
        self.emit_add_imm(4, 4, 1)?;
        self.emit_branch(scan);

        self.place_label(byte_diff);
        let byte_order_cond = match op {
            BinOp::Lt | BinOp::Le => 0xB, // left byte < right byte
            BinOp::Gt | BinOp::Ge => 0xC, // left byte > right byte
            _ => unreachable!(),
        };
        let byte_cond = if branch_if_true {
            byte_order_cond
        } else {
            byte_order_cond ^ 1
        };
        self.emit_bcond_label(byte_cond, label);
        self.emit_branch(done);

        self.place_label(length_decision);
        let len_cond = match op {
            BinOp::Lt => 0xB,
            BinOp::Le => 0xD,
            BinOp::Gt => 0xC,
            BinOp::Ge => 0xA,
            _ => unreachable!(),
        };
        let len_cond = if branch_if_true {
            len_cond
        } else {
            len_cond ^ 1
        };
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xEB02_013F, "cmp x9, x2"),
            ArmMode::Arm32 => self.emit_word(0xE159_0002, "cmp r9, r2"),
        }
        self.emit_bcond_label(len_cond, label);
        self.emit_branch(done);

        self.place_label(done);
        self.emit_reclaim_compare_sources(
            left_is_allocated,
            right_is_allocated,
            left_cleanup_ptr_slot,
            left_cleanup_len_slot,
            right_cleanup_ptr_slot,
            right_cleanup_len_slot,
        )?;
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_reclaim_compare_sources(
        &mut self,
        left_is_allocated: bool,
        right_is_allocated: bool,
        left_ptr_slot: usize,
        left_len_slot: usize,
        right_ptr_slot: usize,
        right_len_slot: usize,
    ) -> Result<()> {
        if left_is_allocated {
            self.emit_munmap_slots(left_ptr_slot, left_len_slot)?;
        }
        if right_is_allocated {
            self.emit_munmap_slots(right_ptr_slot, right_len_slot)?;
        }
        Ok(())
    }

    fn emit_compare_branch(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        label: usize,
        branch_if_true: bool,
    ) -> Result<()> {
        if self.is_string_expr(left) || self.is_string_expr(right) {
            if matches!(op, BinOp::Eq | BinOp::Ne) {
                return self.emit_string_compare_branch(op, left, right, label, branch_if_true);
            }
            return self.emit_string_order_compare_branch(op, left, right, label, branch_if_true);
        }
        self.emit_expr(left, 0)?;
        self.emit_expr(right, 1)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0xEB01_001F, "cmp x0, x1");
                let (cond, name) = match op {
                    BinOp::Eq => (0, "eq"),
                    BinOp::Ne => (1, "ne"),
                    BinOp::Lt => (0xB, "lt"),
                    BinOp::Le => (0xD, "le"),
                    BinOp::Gt => (0xC, "gt"),
                    BinOp::Ge => (0xA, "ge"),
                    _ => return Err(BasicError::new("ARM compiler: bad comparison")),
                };
                let cond = if branch_if_true { cond } else { cond ^ 1 };
                let name = if branch_if_true {
                    name
                } else {
                    arm64_cond_name(cond)
                };
                let at = self.bytes.len();
                self.emit_word(0x5400_0000 | cond, format!("b.{} L{}", name, label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::Cond(cond),
                    reg: 0,
                });
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE150_0001, "cmp r0, r1");
                let (cond, name) = match op {
                    BinOp::Eq => (0x0, "eq"),
                    BinOp::Ne => (0x1, "ne"),
                    BinOp::Lt => (0xB, "lt"),
                    BinOp::Le => (0xD, "le"),
                    BinOp::Gt => (0xC, "gt"),
                    BinOp::Ge => (0xA, "ge"),
                    _ => return Err(BasicError::new("ARM compiler: bad comparison")),
                };
                let cond = if branch_if_true { cond } else { cond ^ 1 };
                let name = if branch_if_true {
                    name
                } else {
                    arm32_cond_name(cond)
                };
                let at = self.bytes.len();
                self.emit_word(0x0A00_0000 | (cond << 28), format!("b{} L{}", name, label));
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::Cond(cond),
                    reg: 0,
                });
            }
        }
        Ok(())
    }

    fn branch_if(&mut self, expr: &Expr, label: usize, branch_if_true: bool) -> Result<()> {
        if let Expr::Binary(op, left, right) = expr {
            if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                return self.emit_compare_branch(*op, left, right, label, branch_if_true);
            }
        }
        self.emit_expr(expr, 0)?;
        self.emit_cbz(0, label, branch_if_true);
        Ok(())
    }

    fn patch_labels(&mut self) -> Result<()> {
        for fixup in self.fixups.clone() {
            let target = *self.labels.get(&fixup.label).ok_or_else(|| {
                BasicError::new(format!("ARM compiler: missing label {}", fixup.label))
            })?;
            let at = fixup.at;
            match fixup.kind {
                FixupKind::B => {
                    let delta = target as isize - at as isize;
                    let imm = delta / 4;
                    match self.mode {
                        ArmMode::Arm64 => {
                            let word = 0x1400_0000 | ((imm as u32) & 0x03FF_FFFF);
                            self.write_word(at, word)?;
                        }
                        ArmMode::Arm32 => {
                            let d = (target as isize - (at as isize + 8)) / 4;
                            let word = 0xEA00_0000 | ((d as u32) & 0x00FF_FFFF);
                            self.write_word(at, word)?;
                        }
                    }
                }
                FixupKind::Bl => {
                    let delta = target as isize - at as isize;
                    match self.mode {
                        ArmMode::Arm64 => {
                            let word = 0x9400_0000 | ((delta / 4) as u32 & 0x03FF_FFFF);
                            self.write_word(at, word)?;
                        }
                        ArmMode::Arm32 => {
                            let d = (target as isize - (at as isize + 8)) / 4;
                            let word = 0xEB00_0000 | ((d as u32) & 0x00FF_FFFF);
                            self.write_word(at, word)?;
                        }
                    }
                }
                FixupKind::Cbz | FixupKind::Cbnz => {
                    let delta = target as isize - at as isize;
                    let imm = (delta / 4) as u32 & 0x7FFFF;
                    let base = if matches!(fixup.kind, FixupKind::Cbnz) {
                        0xB500_0000
                    } else {
                        0xB400_0000
                    };
                    self.write_word(at, base | (imm << 5) | fixup.reg)?;
                }
                FixupKind::AdrLabel => {
                    match self.mode {
                        ArmMode::Arm64 => {
                            let delta = target as isize - at as isize;
                            if !(-(1 << 20)..(1 << 20)).contains(&delta) {
                                return Err(BasicError::new(
                                    "ARM compiler: code label out of ADR range",
                                ));
                            }
                            let imm = delta as i32;
                            let word = 0x1000_0000
                                | (((imm & 3) as u32) << 29)
                                | ((((imm >> 2) as u32) & 0x7FFFF) << 5)
                                | fixup.reg;
                            self.write_word(at, word)?;
                        }
                        ArmMode::Arm32 => {
                            // Absolute address (ELF is linked at 0x400000), as in patch_data.
                            let elf_base: usize = if self.baremetal {
                                0x4000_0000
                            } else {
                                0x400_000
                            };
                            const HEADER_LEN: usize = 52 + 32;
                            let runtime_target = elf_base + HEADER_LEN + target;
                            let low = (runtime_target & 0xFFFF) as u32;
                            let high = ((runtime_target >> 16) & 0xFFFF) as u32;
                            let movw = 0xE300_0000
                                | (((low >> 12) & 0xF) << 16)
                                | (fixup.reg << 12)
                                | (low & 0xFFF);
                            let movt = 0xE340_0000
                                | (((high >> 12) & 0xF) << 16)
                                | (fixup.reg << 12)
                                | (high & 0xFFF);
                            self.write_word(at, movw)?;
                            self.write_word(at + 4, movt)?;
                        }
                    }
                }
                FixupKind::Cond(cond) => {
                    let delta = target as isize - at as isize;
                    match self.mode {
                        ArmMode::Arm64 => {
                            let base = 0x5400_0000 | ((delta / 4) as u32 & 0x7FFFF) << 5 | cond;
                            self.write_word(at, base)?;
                        }
                        ArmMode::Arm32 => {
                            let d = (target as isize - (at as isize + 8)) / 4;
                            let base = 0x0A00_0000 | (cond << 28) | ((d as u32) & 0x00FF_FFFF);
                            self.write_word(at, base)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn write_word(&mut self, at: usize, word: u32) -> Result<()> {
        if at + 4 > self.bytes.len() {
            return Err(BasicError::new("ARM compiler: bad fixup"));
        }
        self.bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
        Ok(())
    }

    fn line_label(&mut self, number: u32) -> usize {
        if let Some(label) = self.line_labels.get(&number).copied() {
            return label;
        }
        let label = self.new_label();
        self.line_labels.insert(number, label);
        label
    }

    fn ensure_gosub_stack(&mut self) -> (usize, usize) {
        if let Some(stack_offset) = self.gosub_stack_offset {
            return (stack_offset, self.gosub_sp_offset);
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let stack_offset = self.data.len();
        self.data.extend_from_slice(&vec![0; 256 * slot_size]);
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let sp_offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size]);
        self.gosub_stack_offset = Some(stack_offset);
        self.gosub_sp_offset = sp_offset;
        (stack_offset, sp_offset)
    }

    fn emit_gosub(&mut self, target_line: u32) -> Result<()> {
        let target_label = self.line_label(target_line);
        let (stack_offset, sp_offset) = self.ensure_gosub_stack();
        let shifts = if self.mode == ArmMode::Arm64 { 3 } else { 2 };
        let after_label = self.new_label();
        // Push the address of the instruction after the branch (the return
        // point) at stack[sp]; sp++. A plain branch (not BL) transfers to the
        // subroutine, whose RETURN pops this address into LR and rets.
        self.emit_load_private_num(3, sp_offset)?;
        self.emit_adr(12, stack_offset);
        self.emit_move(4, 3)?;
        for _ in 0..shifts {
            self.emit_add_regs(4, 4, 4);
        }
        self.emit_add_regs(12, 12, 4);
        self.emit_adr_label(0, after_label);
        self.emit_store_base(0, 12)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_store_private_num(3, sp_offset)?;
        self.emit_branch(target_label);
        self.place_label(after_label);
        Ok(())
    }

    fn emit_gosub_return(&mut self) -> Result<()> {
        let Some(done_label) = self.done_label else {
            return Err(BasicError::new("ARM compiler: return outside function"));
        };
        let (stack_offset, sp_offset) = self.ensure_gosub_stack();
        let lr_reg = if self.mode == ArmMode::Arm64 { 30 } else { 14 };
        let shifts = if self.mode == ArmMode::Arm64 { 3 } else { 2 };
        // Empty stack: RETURN without GOSUB ends the program (valid programs
        // only reach here via a matching GOSUB).
        self.emit_load_private_num(3, sp_offset)?;
        self.emit_cmp_imm(3, 0);
        self.emit_bcond_label(0, done_label); // eq => no matching GOSUB
        self.emit_sub_imm(3, 3, 1)?;
        self.emit_store_private_num(3, sp_offset)?;
        self.emit_adr(12, stack_offset);
        self.emit_move(4, 3)?;
        for _ in 0..shifts {
            self.emit_add_regs(4, 4, 4);
        }
        self.emit_add_regs(12, 12, 4);
        self.emit_load_base(lr_reg, 12)?;
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xD65F_03C0, "ret"),
            ArmMode::Arm32 => self.emit_word(0xE12F_FF1E, "bx lr"),
        }
        Ok(())
    }

    /// `ON index GOTO|GOSUB line,...` (1-based; out of range falls
    /// through). Targets must be literal line numbers.
    fn emit_on_dispatch(&mut self, index: &Expr, gosub: bool, targets: &[Expr]) -> Result<()> {
        if self.mode == ArmMode::Arm32 && targets.len() > 255 {
            return Err(BasicError::new(
                "ARM compiler: ON dispatch too many targets",
            ));
        }
        let mut lines: Vec<u32> = Vec::new();
        for target in targets {
            let value = native_dim_const(target)?;
            if value < 0 || value > u32::MAX as i64 {
                return Err(BasicError::new(
                    "ARM compiler: ON target must be a line number",
                ));
            }
            lines.push(value as u32);
        }
        self.emit_expr(index, 0)?;
        if lines.is_empty() {
            return Ok(());
        }
        let end_label = self.new_label();
        let mut dispatch_labels: Vec<usize> = Vec::new();
        for i in 0..lines.len() {
            let label = self.new_label();
            dispatch_labels.push(label);
            self.emit_cmp_imm(0, (i + 1) as u32);
            self.emit_bcond_label(0, label); // eq
        }
        self.emit_branch(end_label);
        for (label, line) in dispatch_labels.into_iter().zip(lines.iter()) {
            self.place_label(label);
            if gosub {
                self.emit_gosub(*line)?;
            } else {
                let target_label = self.line_label(*line);
                self.emit_branch(target_label);
            }
            self.emit_branch(end_label);
        }
        self.place_label(end_label);
        Ok(())
    }

    /// `LINE INPUT` console form: one raw line per target (string
    /// targets only; numeric targets keep their string form in the
    /// hosted model and have no native slot representation).
    fn emit_line_input(
        &mut self,
        channel: &Option<Box<Expr>>,
        targets: &[(String, Vec<Expr>)],
    ) -> Result<()> {
        if targets.iter().any(|(_, indices)| !indices.is_empty()) {
            return Err(BasicError::new(
                "ARM compiler: LINE INPUT array element not native yet",
            ));
        }
        let names: Vec<String> = targets.iter().map(|(name, _)| name.clone()).collect();
        match channel {
            None => {
                if names.iter().any(|name| !name.ends_with('$')) {
                    return Err(BasicError::new(
                        "ARM compiler: LINE INPUT numeric target not native yet",
                    ));
                }
                self.emit_input(&names)
            }
            Some(channel_expr) => {
                if names.iter().any(|name| !name.ends_with('$')) {
                    return Err(BasicError::new("ARM compiler: Type mismatch"));
                }
                self.emit_line_input_hash(channel_expr, &names)
            }
        }
    }

    /// `LINE INPUT#channel, A$...`: one whole raw line per target
    /// from the channel file (no comma splitting, unlike INPUT#).
    fn emit_line_input_hash(&mut self, channel: &Expr, names: &[String]) -> Result<()> {
        if self.baremetal {
            return Err(BasicError::new(
                "ARM compiler: file channels not available baremetal",
            ));
        }
        const BUFFER_LEN: usize = 256;
        const MAX_STORED: i64 = 255;
        self.ensure_channel_table();
        for name in names {
            let buffer_offset = self.data.len();
            self.data.extend_from_slice(&[0; BUFFER_LEN]);
            let scratch_offset = buffer_offset + BUFFER_LEN - 1;
            let loop_label = self.new_label();
            let read_done = self.new_label();
            let skip_store = self.new_label();
            let strip_done = self.new_label();

            self.emit_expr(channel, 0)?;
            self.emit_channel_fd()?;
            self.emit_move(9, 0)?; // OS fd
            self.emit_adr(3, buffer_offset);
            self.emit_adr(10, scratch_offset);
            self.emit_imm(11, 0)?; // stored length
            self.place_label(loop_label);
            self.emit_move(0, 9)?;
            self.emit_move(1, 10)?;
            self.emit_imm(2, 1)?;
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_imm(8, 63)?; // SYS_read
                    self.emit_word(0xD400_0001, "svc #0");
                }
                ArmMode::Arm32 => {
                    self.emit_imm(7, 3)?; // SYS_read
                    self.emit_word(0xEF00_0000, "svc #0");
                }
            }
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(0xD, read_done); // le => EOF/error
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3940_0146, "ldrb w6, [x10]"),
                ArmMode::Arm32 => self.emit_word(0xE5DA_6000, "ldrb r6, [r10]"),
            }
            self.emit_cmp_imm(6, 10); // newline
            self.emit_bcond_label(0, read_done);
            self.emit_cmp_imm(11, MAX_STORED as u32);
            self.emit_bcond_label(0xA, skip_store); // ge => consume only
            self.emit_move(7, 3)?;
            self.emit_add_regs(7, 7, 11);
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3900_00E6, "strb w6, [x7]"),
                ArmMode::Arm32 => self.emit_word(0xE5C7_6000, "strb r6, [r7]"),
            }
            self.emit_add_imm(11, 11, 1)?;
            self.place_label(skip_store);
            self.emit_branch(loop_label);

            self.place_label(read_done);
            self.emit_cmp_imm(11, 0);
            self.emit_bcond_label(0, strip_done);
            self.emit_move(7, 3)?;
            self.emit_add_regs(7, 7, 11);
            self.emit_sub_imm(7, 7, 1)?;
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3940_00E6, "ldrb w6, [x7]"),
                ArmMode::Arm32 => self.emit_word(0xE5D7_6000, "ldrb r6, [r7]"),
            }
            self.emit_cmp_imm(6, 13); // carriage return
            self.emit_bcond_label(1, strip_done); // ne
            self.emit_sub_imm(11, 11, 1)?;
            self.place_label(strip_done);

            self.emit_move(1, 3)?; // ptr
            self.emit_move(2, 11)?; // len
            self.emit_store_string_var(name, 1, 2)?;
        }
        Ok(())
    }

    fn emit_branch_default_return(&mut self, label: usize) -> Result<()> {
        // Default return (numeric 0 / empty string ptr+len) for early END in FN/PROC.
        self.emit_imm(0, 0)?;
        self.emit_adr(1, 0);
        self.emit_imm(2, 0)?;
        self.emit_branch(label);
        Ok(())
    }

    fn emit_load_var_num(&mut self, reg: u32, name: &str) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.private_slots.get(&key).copied() {
            self.emit_load_private_num(reg, offset)
        } else if let Some(slot) = self.slots.get(&key).copied() {
            self.emit_load(reg, slot)
        } else if let Some(offset) = self.global_num_slots.get(&key).copied() {
            self.emit_load_private_num(reg, offset)
        } else if key == "P%" {
            // P% always exists (hosted default arena): allocate the
            // cave cell on first use so reads before any ASM work.
            self.ensure_asm_cave()?;
            let offset = self.ensure_global_num_slot(&key)?;
            self.emit_load_private_num(reg, offset)
        } else {
            Err(BasicError::new(format!(
                "ARM compiler: unknown variable {name}"
            )))
        }
    }

    fn emit_store_var_num(&mut self, reg: u32, name: &str) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.private_slots.get(&key).copied() {
            self.emit_store_private_num(reg, offset)
        } else if let Some(slot) = self.slots.get(&key).copied() {
            self.emit_store(reg, slot)
        } else if let Some(offset) = self.global_num_slots.get(&key).copied() {
            self.emit_store_private_num(reg, offset)
        } else if key == "P%" {
            self.ensure_asm_cave()?;
            let offset = self.ensure_global_num_slot(&key)?;
            self.emit_store_private_num(reg, offset)
        } else {
            Err(BasicError::new("ARM compiler: variable"))
        }
    }

    fn emit_load_string_var_pair(&mut self, name: &str, ptr_reg: u32, len_reg: u32) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if key == "REPORT$" {
            let off = self.error_cell(2);
            return self.emit_load_private_pair(ptr_reg, len_reg, off);
        }
        if let Some(offset) = self.private_str_slots.get(&key).copied() {
            self.emit_load_private_pair(ptr_reg, len_reg, offset)
        } else if let Some(slot) = self.str_slots.get(&key).copied() {
            self.emit_load(ptr_reg, slot)?;
            self.emit_load(len_reg, slot + 1)
        } else if let Some(offset) = self.global_str_slots.get(&key).copied() {
            self.emit_load_private_pair(ptr_reg, len_reg, offset)
        } else {
            Err(BasicError::new("ARM compiler: string variable"))
        }
    }

    fn ensure_output_fd(&mut self) -> usize {
        if let Some(offset) = self.output_fd_offset {
            return offset;
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size]);
        self.output_fd_offset = Some(offset);
        offset
    }

    fn ensure_channel_table(&mut self) -> (usize, usize) {
        if let Some(table_offset) = self.channel_table_offset {
            return (table_offset, self.channel_next_offset);
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let stride = slot_size * 2;
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let table_offset = self.data.len();
        self.data.extend_from_slice(&vec![0; 16 * stride]);
        for index in 0..16 {
            native_write_data_slot(
                &mut self.data,
                table_offset + index * stride,
                u64::MAX,
                slot_size,
            );
        }
        let next_offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size]);
        native_write_data_slot(&mut self.data, next_offset, 1, slot_size);
        self.channel_table_offset = Some(table_offset);
        self.channel_next_offset = next_offset;
        (table_offset, next_offset)
    }

    fn emit_channel_fd(&mut self) -> Result<()> {
        // Input: BASIC channel id in r0. Output: OS fd in r0, or -1 when the
        // id is out of range or the entry is unused. Clobbers r0, r3, r4, r12.
        let (table_offset, _) = self.ensure_channel_table();
        let bad_label = self.new_label();
        let done_label = self.new_label();
        self.emit_cmp_imm(0, 1);
        self.emit_bcond_label(0xB, bad_label); // lt
        self.emit_imm(3, 17)?;
        self.emit_cmp_reg(0, 3);
        self.emit_bcond_label(0xA, bad_label); // ge
        self.emit_sub_imm(0, 0, 1)?;
        self.emit_adr(12, table_offset);
        self.emit_move(4, 0)?;
        let shifts = if self.mode == ArmMode::Arm64 { 4 } else { 3 };
        for _ in 0..shifts {
            self.emit_add_regs(4, 4, 4);
        }
        self.emit_add_regs(12, 12, 4);
        self.emit_load_base(0, 12)?;
        self.emit_branch(done_label);
        self.place_label(bad_label);
        self.emit_imm(0, -1)?;
        self.place_label(done_label);
        Ok(())
    }

    fn emit_open(&mut self, upper: &str, arg: &Expr, reg: u32) -> Result<()> {
        if self.baremetal {
            return Err(BasicError::new(
                "ARM compiler: file channels not available baremetal",
            ));
        }
        let (flags, kind): (u32, i64) = match upper {
            // O_RDONLY, O_WRONLY|O_CREAT|O_TRUNC, O_RDWR|O_CREAT (octal bits)
            "OPENIN" => (0, 0),
            "OPENUP" => (66, 1),
            _ => (577, 1),
        };
        let (table_offset, next_offset) = self.ensure_channel_table();
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 } as u32;
        let is_allocated = self.is_allocated_string_expr(arg);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let ptr_slot = base;
        let len_slot = base + 1;
        if is_allocated {
            self.temp_cursor += 2;
        }
        self.emit_string_value_to(arg, 1, 2)?; // path ptr in r1, len in r2
        if is_allocated {
            self.emit_store(1, ptr_slot)?;
            self.emit_store(2, len_slot)?;
        }
        // openat needs a NUL-terminated path, but native strings are
        // ptr+len with no terminator (literals run into following
        // data). Copy up to 255 bytes into a scratch buffer and
        // NUL-terminate it; the path pointer for the syscall is the
        // scratch base in r1 afterwards.
        let scratch_offset = self.data.len();
        self.data.extend_from_slice(&[0; 256]);
        let copy_loop = self.new_label();
        let copy_done = self.new_label();
        self.emit_move(5, 1)?; // src cursor
        self.emit_adr(7, scratch_offset);
        self.emit_move(6, 7)?; // dst cursor
        self.emit_imm(8, 0)?; // count
        self.emit_imm(10, 255)?;
        self.place_label(copy_loop);
        self.emit_cmp_reg(8, 10);
        self.emit_bcond_label(0xA, copy_done); // ge => scratch full
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0, copy_done); // eq => src exhausted
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_00A9, "ldrb w9, [x5]"),
            ArmMode::Arm32 => self.emit_word(0xE5D5_9000, "ldrb r9, [r5]"),
        }
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_00C9, "strb w9, [x6]"),
            ArmMode::Arm32 => self.emit_word(0xE5C6_9000, "strb r9, [r6]"),
        }
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(6, 6, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_add_imm(8, 8, 1)?;
        self.emit_branch(copy_loop);
        self.place_label(copy_done);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_00DF, "strb wzr, [x6]"),
            ArmMode::Arm32 => {
                self.emit_imm(8, 0)?;
                self.emit_word(0xE5C6_8000, "strb r8, [r6]");
            }
        }
        self.emit_move(1, 7)?; // NUL-terminated path in r1
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(0, -100)?; // AT_FDCWD
                self.emit_imm(2, flags as i64)?;
                self.emit_imm(3, 420)?; // 0666
                self.emit_imm(8, 56)?; // SYS_openat
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_move(0, 1)?; // path
                self.emit_imm(1, flags as i64)?;
                self.emit_imm(2, 420)?;
                self.emit_imm(7, 5)?; // SYS_open
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        // r0 = OS fd (negative on failure, matching native forgiving model)
        self.emit_load_private_num(3, next_offset)?; // BASIC id in r3
        let skip_store = self.new_label();
        self.emit_imm(4, 17)?;
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, skip_store); // ge => beyond 16 channels
        self.emit_adr(12, table_offset);
        self.emit_move(4, 3)?;
        self.emit_sub_imm(4, 4, 1)?;
        let shifts = if self.mode == ArmMode::Arm64 { 4 } else { 3 };
        for _ in 0..shifts {
            self.emit_add_regs(4, 4, 4);
        }
        self.emit_add_regs(12, 12, 4);
        self.emit_store_base(0, 12)?; // fd field
        self.emit_imm(4, kind)?;
        self.emit_add_imm(12, 12, slot_size)?;
        self.emit_store_base(4, 12)?; // kind field
        self.place_label(skip_store);
        // Capture the BASIC id in the result register before incrementing
        // the next-id cell (r3 currently holds the id).
        let result_reg = if reg == 3 { 11 } else { reg };
        self.emit_move(result_reg, 3)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_store_private_num(3, next_offset)?;
        if is_allocated {
            self.emit_move(10, result_reg)?;
            self.emit_munmap_slots(ptr_slot, len_slot)?;
            self.emit_move(result_reg, 10)?;
        }
        if reg == 3 {
            self.emit_move(3, result_reg)?;
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_load_buffer_byte(&mut self, buffer_offset: usize, index_reg: u32) -> Result<()> {
        // Load buffer[index_reg] into r6. Clobbers r3 and r6.
        self.emit_adr(3, buffer_offset);
        self.emit_add_regs(3, 3, index_reg);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0066, "ldrb w6, [x3]"),
            ArmMode::Arm32 => self.emit_word(0xE5D3_6000, "ldrb r6, [r3]"),
        }
        Ok(())
    }

    fn emit_print_hash(
        &mut self,
        channel: &Expr,
        items: &[PrintItem],
        newline: bool,
    ) -> Result<()> {
        if self.baremetal {
            return Err(BasicError::new(
                "ARM compiler: file channels not available baremetal",
            ));
        }
        let output_fd_offset = self.ensure_output_fd();
        self.ensure_channel_table();
        let saved_cursor = self.temp_cursor;
        let fd_slot = self.temp_base + self.temp_cursor;
        self.temp_cursor += 1;
        self.emit_expr(channel, 0)?;
        self.emit_channel_fd()?; // fd in r0 (-1 when bad/unused)
        self.emit_store(0, fd_slot)?;
        self.emit_store_private_num(0, output_fd_offset)?;
        let result = self.emit_print(items, newline);
        self.emit_imm(0, 1)?;
        self.emit_store_private_num(0, output_fd_offset)?;
        self.temp_cursor = saved_cursor;
        result
    }

    fn emit_input_hash(&mut self, channel: &Expr, names: &[String]) -> Result<()> {
        if self.baremetal {
            return Err(BasicError::new(
                "ARM compiler: file channels not available baremetal",
            ));
        }

        // Read one line from the channel file, split on commas, trim fields,
        // and assign to names (missing fields become "" / 0). Mirrors hosted
        // INPUT# including its forgiving native defaults for missing fields.
        const BUFFER_LEN: usize = 256;
        const MAX_STORED: i64 = 255;
        self.ensure_channel_table();
        let buffer_offset = self.data.len();
        self.data.extend_from_slice(&[0; BUFFER_LEN]);
        let scratch_offset = buffer_offset + BUFFER_LEN - 1;
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let cursor_slot = base;
        let total_slot = base + 1;
        let start_slot = base + 2;
        let end_slot = base + 3;
        self.temp_cursor += 4;

        let loop_label = self.new_label();
        let read_done = self.new_label();
        let skip_store = self.new_label();
        let strip_done = self.new_label();

        self.emit_expr(channel, 0)?;
        self.emit_channel_fd()?;
        self.emit_move(9, 0)?; // OS fd
        self.emit_adr(3, buffer_offset);
        self.emit_adr(10, scratch_offset);
        self.emit_imm(11, 0)?; // stored length
        self.place_label(loop_label);
        self.emit_move(0, 9)?;
        self.emit_move(1, 10)?;
        self.emit_imm(2, 1)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 63)?; // SYS_read
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 3)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0xD, read_done); // le => EOF/error
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_0146, "ldrb w6, [x10]"),
            ArmMode::Arm32 => self.emit_word(0xE5DA_6000, "ldrb r6, [r10]"),
        }
        self.emit_cmp_imm(6, 10); // newline
        self.emit_bcond_label(0, read_done);
        self.emit_cmp_imm(11, MAX_STORED as u32);
        self.emit_bcond_label(0xA, skip_store); // ge => consume only
        self.emit_move(7, 3)?;
        self.emit_add_regs(7, 7, 11);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3900_00E6, "strb w6, [x7]"),
            ArmMode::Arm32 => self.emit_word(0xE5C7_6000, "strb r6, [r7]"),
        }
        self.emit_add_imm(11, 11, 1)?;
        self.place_label(skip_store);
        self.emit_branch(loop_label);

        self.place_label(read_done);
        self.emit_cmp_imm(11, 0);
        self.emit_bcond_label(0, strip_done);
        self.emit_move(7, 3)?;
        self.emit_add_regs(7, 7, 11);
        self.emit_sub_imm(7, 7, 1)?;
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0x3940_00E6, "ldrb w6, [x7]"),
            ArmMode::Arm32 => self.emit_word(0xE5D7_6000, "ldrb r6, [r7]"),
        }
        self.emit_cmp_imm(6, 13); // carriage return
        self.emit_bcond_label(1, strip_done); // ne
        self.emit_sub_imm(11, 11, 1)?;
        self.place_label(strip_done);

        self.emit_store(11, total_slot)?;
        self.emit_imm(0, 0)?;
        self.emit_store(0, cursor_slot)?;

        for name in names {
            let is_str = name.ends_with('$');
            let trim_start = self.new_label();
            let trim_done = self.new_label();
            let advance = self.new_label();
            let scan = self.new_label();
            let scan_done = self.new_label();
            let trim_trail = self.new_label();
            let trail_dec = self.new_label();
            let trim_trail_done = self.new_label();
            let next_field = self.new_label();

            // skip leading spaces/tabs
            self.place_label(trim_start);
            self.emit_load(0, cursor_slot)?;
            self.emit_load(1, total_slot)?;
            self.emit_cmp_reg(0, 1);
            self.emit_bcond_label(0xA, trim_done); // ge
            self.emit_load_buffer_byte(buffer_offset, 0)?;
            self.emit_cmp_imm(6, 32);
            self.emit_bcond_label(0, advance); // eq space
            self.emit_cmp_imm(6, 9);
            self.emit_bcond_label(0, advance); // eq tab
            self.emit_branch(trim_done);
            self.place_label(advance);
            self.emit_load(0, cursor_slot)?;
            self.emit_add_imm(0, 0, 1)?;
            self.emit_store(0, cursor_slot)?;
            self.emit_branch(trim_start);
            self.place_label(trim_done);
            self.emit_load(0, cursor_slot)?;
            self.emit_store(0, start_slot)?;

            // scan to comma or end
            self.place_label(scan);
            self.emit_load(0, cursor_slot)?;
            self.emit_load(1, total_slot)?;
            self.emit_cmp_reg(0, 1);
            self.emit_bcond_label(0xA, scan_done); // ge
            self.emit_load_buffer_byte(buffer_offset, 0)?;
            self.emit_cmp_imm(6, 44); // comma
            self.emit_bcond_label(0, scan_done);
            self.emit_load(0, cursor_slot)?;
            self.emit_add_imm(0, 0, 1)?;
            self.emit_store(0, cursor_slot)?;
            self.emit_branch(scan);
            self.place_label(scan_done);
            self.emit_load(0, cursor_slot)?;
            self.emit_store(0, end_slot)?;

            // trim trailing spaces/tabs
            self.place_label(trim_trail);
            self.emit_load(0, end_slot)?;
            self.emit_load(1, start_slot)?;
            self.emit_cmp_reg(0, 1);
            self.emit_bcond_label(0xD, trim_trail_done); // le => empty
            self.emit_load(0, end_slot)?;
            self.emit_sub_imm(0, 0, 1)?;
            self.emit_load_buffer_byte(buffer_offset, 0)?;
            self.emit_cmp_imm(6, 32);
            self.emit_bcond_label(0, trail_dec);
            self.emit_cmp_imm(6, 9);
            self.emit_bcond_label(0, trail_dec);
            self.emit_branch(trim_trail_done);
            self.place_label(trail_dec);
            self.emit_load(0, end_slot)?;
            self.emit_sub_imm(0, 0, 1)?;
            self.emit_store(0, end_slot)?;
            self.emit_branch(trim_trail);
            self.place_label(trim_trail_done);

            // ptr/len in regs 1/2
            self.emit_adr(1, buffer_offset);
            self.emit_load(3, start_slot)?;
            self.emit_add_regs(1, 1, 3);
            self.emit_load(2, end_slot)?;
            self.emit_load(4, start_slot)?;
            self.emit_sub_regs(2, 2, 4);
            if is_str {
                self.emit_store_string_var(name, 1, 2)?;
            } else {
                self.emit_val_regs(0)?;
                self.emit_store_var_num(0, name)?;
            }

            // advance past comma
            self.emit_load(0, cursor_slot)?;
            self.emit_load(1, total_slot)?;
            self.emit_cmp_reg(0, 1);
            self.emit_bcond_label(0xA, next_field); // ge
            self.emit_load_buffer_byte(buffer_offset, 0)?;
            self.emit_cmp_imm(6, 44);
            self.emit_bcond_label(1, next_field); // ne
            self.emit_load(0, cursor_slot)?;
            self.emit_add_imm(0, 0, 1)?;
            self.emit_store(0, cursor_slot)?;
            self.place_label(next_field);
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_close_hash(&mut self, channel: &Expr) -> Result<()> {
        if self.baremetal {
            return Err(BasicError::new(
                "ARM compiler: file channels not available baremetal",
            ));
        }

        let (table_offset, _) = self.ensure_channel_table();
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let stride = slot_size * 2;
        let saved_cursor = self.temp_cursor;
        let id_slot = self.temp_base + self.temp_cursor;
        self.temp_cursor += 1;
        let done_label = self.new_label();
        let all_label = self.new_label();

        self.emit_expr(channel, 0)?;
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0, all_label); // eq => close all
        self.emit_store(0, id_slot)?;
        self.emit_channel_fd()?;
        self.emit_move(9, 0)?; // OS fd
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0xB, done_label); // lt => nothing to close
        self.emit_imm(0, 0)?;
        self.emit_move(0, 9)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 57)?; // SYS_close
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 6)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        // clear the table entry
        self.emit_adr(12, table_offset);
        self.emit_load(4, id_slot)?;
        self.emit_sub_imm(4, 4, 1)?;
        let shifts = if self.mode == ArmMode::Arm64 { 4 } else { 3 };
        for _ in 0..shifts {
            self.emit_add_regs(4, 4, 4);
        }
        self.emit_add_regs(12, 12, 4);
        self.emit_imm(5, -1)?;
        self.emit_store_base(5, 12)?;
        self.emit_branch(done_label);

        self.place_label(all_label);
        let loop_label = self.new_label();
        let next_label = self.new_label();
        self.emit_adr(12, table_offset);
        self.emit_imm(3, 1)?;
        self.place_label(loop_label);
        self.emit_imm(4, 17)?;
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, done_label); // ge
        self.emit_load_base(0, 12)?;
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0xB, next_label); // lt => unused
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(8, 57)?;
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(7, 6)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        self.emit_imm(4, -1)?;
        self.emit_store_base(4, 12)?;
        self.place_label(next_label);
        self.emit_add_imm(12, 12, stride as u32)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(loop_label);

        self.place_label(done_label);
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn ensure_error_cells(&mut self) -> usize {
        // Slots: 0 ERR, 1 ERL, 2 REPORT$ ptr, 3 REPORT$ len, 4 handler-active flag.
        if let Some(offset) = self.error_state_offset {
            return offset;
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size * 5]);
        self.error_state_offset = Some(offset);
        offset
    }

    fn error_cell(&mut self, index: usize) -> usize {
        let base = self.ensure_error_cells();
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        base + index * slot_size
    }

    fn emit_error_stmt(&mut self, code: &Option<Expr>, message: &Expr) -> Result<()> {
        let err_off = self.error_cell(0);
        let erl_off = self.error_cell(1);
        let report_off = self.error_cell(2);
        let active_off = self.error_cell(4);
        match code {
            Some(expr) => self.emit_expr(expr, 0)?,
            None => self.emit_imm(0, 0)?,
        }
        self.emit_store_private_num(0, err_off)?;
        self.emit_imm(0, self.current_line as i64)?;
        self.emit_store_private_num(0, erl_off)?;
        self.emit_string_value_to(message, 1, 2)?;
        self.emit_store_private_pair(1, 2, report_off)?;

        if let Some(label) = self.return_label {
            // Inside a PROC/FN the main-program handler cannot be jumped to
            // (different frame): return defaults to the caller (see README
            // limitations in commit history; handler runs only at top level).
            self.emit_branch_default_return(label)?;
            return Ok(());
        }
        if let Some(done) = self.done_label {
            self.emit_load_private_num(0, active_off)?;
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(1, done); // ne => already in a handler
        }
        self.emit_imm(0, 1)?;
        self.emit_store_private_num(0, active_off)?;
        if let Some(handler) = self.error_handler.take() {
            for stmt in &handler {
                match stmt {
                    Stmt::ProcCall {
                        name,
                        args,
                        ret_args,
                    } => compile_native_proc_call(self, name, args, ret_args)?,
                    Stmt::Return | Stmt::ReturnValue(_) => {
                        if let Some(done) = self.done_label {
                            self.emit_branch(done);
                        }
                    }
                    Stmt::Exit(kind)
                        if matches!(
                            kind.to_ascii_uppercase().as_str(),
                            "PROC" | "FN" | "PROC/FN"
                        ) =>
                    {
                        if let Some(done) = self.done_label {
                            self.emit_branch(done);
                        }
                    }
                    _ => compile_native_stmt(self, stmt)?,
                }
            }
            self.error_handler = Some(handler);
        }
        if let Some(done) = self.done_label {
            self.emit_branch(done);
        }
        Ok(())
    }

    fn ensure_rng_state(&mut self) -> usize {
        if let Some(offset) = self.rng_state_offset {
            return offset;
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let offset = self.data.len();
        // Hosted RNG seed (Runtime::new). Stored little-endian so the ARM32
        // low word sits at offset and the high word at offset+4.
        self.data
            .extend_from_slice(&0x5EED_1234_ABCD_0001u64.to_le_bytes());
        self.rng_state_offset = Some(offset);
        offset
    }

    fn emit_update_rng(&mut self, state_offset: usize) -> Result<()> {
        // Advance the hosted LCG: state = state*6364136223846793005 +
        // 1442695040888963407 (mod 2^64). Leaves S = state>>11: in x0 on
        // AArch64; split as sh=r4 (S>>32, 21 bits) and slo=r5 (S low32) on ARM32.
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_adr(12, state_offset);
                self.emit_load_base(0, 12)?;
                self.emit_imm(1, 6364136223846793005)?;
                // mul x0, x0, x1
                self.emit_word(0x9B00_0000 | (1 << 16) | (0x1F << 10), "mul x0, x0, x1");
                self.emit_imm(1, 1442695040888963407)?;
                self.emit_add_regs(0, 0, 1);
                self.emit_store_base(0, 12)?;
                // lsr x0, x0, #11
                self.emit_word(0xD340_0000 | (11 << 16) | (63 << 10), "lsr x0, x0, #11");
            }
            ArmMode::Arm32 => {
                // r0 = state lo, r1 = state hi
                self.emit_adr(12, state_offset);
                self.emit_load_base(0, 12)?;
                self.emit_add_imm(12, 12, 4)?;
                self.emit_load_base(1, 12)?;
                // umull r2, r3, r0, r4(c0) ; r2/r3 = s0*c0 (64-bit)
                self.emit_imm(4, 0x4C95_7F2D)?;
                self.emit_word(
                    0xE080_0000 | (3 << 16) | (2 << 12) | (4 << 8) | 0x90,
                    "umull r2, r3, r0, r4",
                );
                // r3 += s0*c1 (low32)
                self.emit_imm(4, 0x5851_F42D)?;
                self.emit_word(0xE000_0090 | (5 << 16) | (4 << 8), "mul r5, r0, r4");
                self.emit_add_regs(3, 3, 5);
                // r3 += s1*c0 (low32)
                self.emit_imm(4, 0x4C95_7F2D)?;
                self.emit_word(0xE000_0090 | (5 << 16) | (4 << 8) | 1, "mul r5, r1, r4");
                self.emit_add_regs(3, 3, 5);
                // r2 += A_lo (adds, carry into r3 via adc with r4=0)
                self.emit_imm(4, 0xF767_814F)?;
                self.emit_word(0xE090_0000 | (2 << 16) | (2 << 12) | 4, "adds r2, r2, r4");
                self.emit_word(0xE3A0_4000, "mov r4, #0");
                self.emit_word(0xE0A0_0000 | (3 << 16) | (3 << 12) | 4, "adc r3, r3, r4");
                // r3 += A_hi
                self.emit_imm(4, 0x1405_7B7E)?;
                self.emit_add_regs(3, 3, 4);
                // store new state
                self.emit_adr(12, state_offset);
                self.emit_store_base(2, 12)?;
                self.emit_add_imm(12, 12, 4)?;
                self.emit_store_base(3, 12)?;
                // sh = hi >> 11 -> r4 ; slo = (lo>>11) | ((hi&0x7FF)<<21) -> r5
                self.emit_word(
                    0xE1A0_0000 | (4 << 12) | (11 << 7) | (1 << 5) | 3,
                    "lsr r4, r3, #11",
                );
                self.emit_word(
                    0xE1A0_0000 | (5 << 12) | (11 << 7) | (1 << 5) | 2,
                    "lsr r5, r2, #11",
                );
                self.emit_imm(6, 0x7FF)?;
                self.emit_word(0xE000_0000 | (3 << 16) | (6 << 12) | 6, "and r6, r3, r6");
                self.emit_word(0xE1A0_0000 | (6 << 12) | (21 << 7) | 6, "lsl r6, r6, #21");
                self.emit_add_regs(5, 5, 6);
            }
        }
        Ok(())
    }

    fn emit_rnd(&mut self, arg: Option<&Expr>, reg: u32) -> Result<()> {
        // Hosted RND(n): floor((state>>11) * |n| / 2^53) after advancing the
        // LCG state; RND()/RND(0) return the raw S = state>>11 integer on
        // native (the hosted float fraction has no integer representation).
        let state_offset = self.ensure_rng_state();
        let saved_cursor = self.temp_cursor;
        let max_slot = self.temp_base + self.temp_cursor;
        let zero_label = self.new_label();
        let done_label = self.new_label();
        if let Some(expr) = arg {
            self.emit_expr(expr, 0)?;
            // max = |value| (unsigned; INT_MIN wraps to 2^63 as u64)
            let abs_done = self.new_label();
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(0xA, abs_done); // ge
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0xCB00_0000 | (0x1F << 5), "neg x0, x0"),
                ArmMode::Arm32 => self.emit_word(0xE260_0000, "rsb r0, r0, #0"),
            }
            self.place_label(abs_done);
            self.emit_store(0, max_slot)?;
            self.temp_cursor += 1;
            self.emit_load(0, max_slot)?;
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(0, zero_label); // eq => RND(0) == RND()
            self.emit_update_rng(state_offset)?;
            match self.mode {
                ArmMode::Arm64 => {
                    // x0 = S; load max into x1
                    self.emit_load(1, max_slot)?;
                    // umulh x2, x0, x1
                    self.emit_word(0x9BC0_7C00 | (1 << 16) | 2, "umulh x2, x0, x1");
                    // mul x3, x0, x1
                    self.emit_word(0x9B00_0000 | (1 << 16) | (0x1F << 10) | 3, "mul x3, x0, x1");
                    // lsl x4, x2, #11 ; lsr x3, x3, #53 ; orr x4, x4, x3
                    self.emit_word(
                        0xD340_0000 | (53 << 16) | (52 << 10) | (2 << 5) | 4,
                        "lsl x4, x2, #11",
                    );
                    self.emit_word(
                        0xD340_0000 | (53 << 16) | (63 << 10) | (3 << 5) | 3,
                        "lsr x3, x3, #53",
                    );
                    self.emit_word(0xAA00_0000 | (3 << 16) | (4 << 5) | 4, "orr x4, x4, x3");
                    if reg != 4 {
                        self.emit_move(reg, 4)?;
                    }
                }
                ArmMode::Arm32 => {
                    // sh=r4, slo=r5; load max into r6
                    self.emit_load(6, max_slot)?;
                    // A = sh*max: umull r0, r1, r4, r6
                    self.emit_word(
                        0xE080_0000 | (1 << 16) | (6 << 8) | 0x90 | 4,
                        "umull r0, r1, r4, r6",
                    );
                    // B = slo*max: umull r2, r3, r5, r6
                    self.emit_word(
                        0xE080_0000 | (3 << 16) | (2 << 12) | (6 << 8) | 0x90 | 5,
                        "umull r2, r3, r5, r6",
                    );
                    // r6 = A_hi << 11
                    self.emit_word(0xE1A0_0000 | (6 << 12) | (11 << 7) | 1, "lsl r6, r1, #11");
                    // r2 = A_lo >> 21
                    self.emit_word(
                        0xE1A0_0000 | (2 << 12) | (21 << 7) | (1 << 5),
                        "lsr r2, r0, #21",
                    );
                    self.emit_add_regs(6, 6, 2);
                    // r7 = ((A_lo & 0x1FFFFF) + B_hi) >> 21
                    self.emit_imm(7, 0x1F_FFFF)?;
                    self.emit_word(0xE000_0000 | (7 << 12) | 7, "and r7, r0, r7");
                    self.emit_add_regs(7, 7, 3);
                    self.emit_word(
                        0xE1A0_0000 | (7 << 12) | (21 << 7) | (1 << 5) | 7,
                        "lsr r7, r7, #21",
                    );
                    self.emit_add_regs(6, 6, 7);
                    if reg != 6 {
                        self.emit_move(reg, 6)?;
                    }
                }
            }
            self.emit_branch(done_label);
        }
        self.place_label(zero_label);
        self.emit_update_rng(state_offset)?;
        match self.mode {
            ArmMode::Arm64 => {
                if reg != 0 {
                    self.emit_move(reg, 0)?;
                }
            }
            ArmMode::Arm32 => {
                // r5 = S low32
                if reg != 5 {
                    self.emit_move(reg, 5)?;
                }
            }
        }
        self.place_label(done_label);
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn emit_neg_reg(&mut self, reg: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xCB00_0000 | (reg << 16) | (0x1F << 5) | reg,
                format!("neg x{}, x{}", reg, reg),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE260_0000 | (reg << 16) | (reg << 12),
                format!("rsb r{}, r{}, #0", reg, reg),
            ),
        }
        Ok(())
    }

    fn emit_round(&mut self, args: &[Expr], reg: u32) -> Result<()> {
        if args.len() == 1 {
            // ROUND(x) rounds half away from zero; identity for integers.
            return self.emit_expr(&args[0], reg);
        }
        if args.len() != 2 {
            return Err(BasicError::new("ARM compiler: ROUND takes 1 or 2 args"));
        }
        let saved_cursor = self.temp_cursor;
        let x_slot = self.temp_base + self.temp_cursor;
        let q_slot = x_slot + 1;
        self.temp_cursor += 2;
        let identity_label = self.new_label();
        let loop_label = self.new_label();
        let loop_done = self.new_label();
        let skip_neg = self.new_label();
        let round_up = self.new_label();
        let q_dec = self.new_label();
        let result_label = self.new_label();
        let done_label = self.new_label();

        self.emit_expr(&args[0], 0)?;
        self.emit_store(0, x_slot)?;
        self.emit_expr(&args[1], 0)?; // places
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0xA, identity_label); // ge => identity for integers
        self.emit_neg_reg(0)?; // kk = -places in r0
        self.emit_move(2, 0)?; // kk in r2
        self.emit_imm(1, 1)?; // f = 1 in r1
        self.place_label(loop_label);
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0xD, loop_done); // le
        self.emit_imm(3, 10)?;
        self.emit_binop(BinOp::Mul, 1, 3)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(loop_label);
        self.place_label(loop_done);
        // q = x / f (truncating)
        self.emit_load(0, x_slot)?;
        self.emit_binop(BinOp::IDiv, 0, 1)?;
        self.emit_store(0, q_slot)?;
        // rem = x % f in r0 -> r2, made absolute
        self.emit_load(0, x_slot)?;
        self.emit_binop(BinOp::Mod, 0, 1)?;
        self.emit_move(2, 0)?;
        self.emit_cmp_imm(2, 0);
        self.emit_bcond_label(0xA, skip_neg); // ge
        self.emit_neg_reg(2)?;
        self.place_label(skip_neg);
        self.emit_imm(3, 2)?;
        self.emit_binop(BinOp::Mul, 2, 3)?; // 2*|rem|
        self.emit_cmp_reg(2, 1);
        self.emit_bcond_label(0xA, round_up); // ge => round half away from zero
        self.emit_load(0, q_slot)?;
        self.emit_branch(result_label);
        self.place_label(round_up);
        self.emit_load(0, q_slot)?;
        self.emit_load(3, x_slot)?;
        self.emit_cmp_imm(3, 0);
        self.emit_bcond_label(0xB, q_dec); // lt
        self.emit_add_imm(0, 0, 1)?;
        self.emit_branch(result_label);
        self.place_label(q_dec);
        self.emit_sub_imm(0, 0, 1)?;
        self.place_label(result_label);
        self.emit_store(0, q_slot)?;
        self.emit_load(0, q_slot)?;
        self.emit_binop(BinOp::Mul, 0, 1)?; // q * f
        self.emit_branch(done_label);
        self.place_label(identity_label);
        self.emit_load(0, x_slot)?;
        self.place_label(done_label);
        if reg != 0 {
            self.emit_move(reg, 0)?;
        }
        self.temp_cursor = saved_cursor;
        Ok(())
    }

    fn ensure_string_arena(&mut self) -> (usize, usize) {
        // Baremetal string allocation arena: 64 KiB of .data plus a bump
        // cursor cell. Returns (cursor cell offset, arena base offset).
        if let Some(base) = self.string_arena_offset {
            return (self.string_arena_cur_offset, base);
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let base = self.data.len();
        self.data.extend_from_slice(&vec![0; 64 * 1024]);
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let cursor = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size]);
        self.string_arena_offset = Some(base);
        self.string_arena_cur_offset = cursor;
        (cursor, base)
    }

    fn emit_bump_alloc(&mut self, len_reg: u32) -> Result<()> {
        // Result pointer in r0; cursor advances by len_reg bytes (string
        // copies are byte-wise, so no alignment rounding is needed).
        let (cursor, _) = self.ensure_string_arena();
        self.emit_adr(12, cursor);
        self.emit_load_base(0, 12)?;
        self.emit_move(2, 0)?;
        self.emit_add_regs(2, 2, len_reg);
        self.emit_store_base(2, 12)
    }

    fn emit_load_private_num(&mut self, reg: u32, data_offset: usize) -> Result<()> {
        let addr = 12u32;
        self.emit_adr(addr, data_offset);
        self.emit_load_base(reg, addr)
    }

    fn emit_store_private_num(&mut self, reg: u32, data_offset: usize) -> Result<()> {
        let addr = 12u32;
        self.emit_adr(addr, data_offset);
        self.emit_store_base(reg, addr)
    }

    fn emit_data_entry_addr(&mut self, pos_reg: u32, addr_reg: u32, table_reg: u32) -> Result<()> {
        // addr = table + pos * stride_bytes (stride is 4 slots: 32 or 16 bytes)
        self.emit_move(addr_reg, pos_reg)?;
        let shifts = if self.mode == ArmMode::Arm64 { 5 } else { 4 };
        for _ in 0..shifts {
            self.emit_add_regs(addr_reg, addr_reg, addr_reg);
        }
        self.emit_add_regs(addr_reg, addr_reg, table_reg);
        Ok(())
    }

    fn emit_load_data_field(&mut self, dst: u32, entry_reg: u32, field: usize) -> Result<()> {
        // field: 0=line, 1=numeric value, 2=string offset rel. table, 3=string len
        let scratch = 11u32;
        self.emit_move(scratch, entry_reg)?;
        if field > 0 {
            let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 } as u32;
            self.emit_add_imm(scratch, scratch, field as u32 * slot_size)?;
        }
        self.emit_load_base(dst, scratch)
    }

    fn emit_read(&mut self, names: &[String]) -> Result<()> {
        for name in names {
            let is_str = name.ends_with('$');
            let store_default = |c: &mut Compiler| -> Result<()> {
                if is_str {
                    c.emit_adr(1, 0);
                    c.emit_imm(2, 0)?;
                    c.emit_store_string_var(name, 1, 2)
                } else {
                    c.emit_imm(0, 0)?;
                    c.emit_store_var_num(0, name)
                }
            };
            let Some(table_offset) = self.data_table_offset else {
                store_default(self)?;
                continue;
            };
            if self.data_count == 0 {
                store_default(self)?;
                continue;
            }
            let default_label = self.new_label();
            let done_label = self.new_label();
            // if pos >= count (unsigned) -> default value
            self.emit_load_private_num(3, self.data_pos_offset)?;
            self.emit_imm(4, self.data_count as i64)?;
            self.emit_cmp_reg(3, 4);
            self.emit_bcond_label(8, default_label); // hi
            self.emit_adr(10, table_offset);
            self.emit_data_entry_addr(3, 5, 10)?;
            if is_str {
                self.emit_load_data_field(1, 5, 2)?;
                self.emit_add_regs(1, 1, 10);
                self.emit_load_data_field(2, 5, 3)?;
                self.emit_store_string_var(name, 1, 2)?;
            } else {
                self.emit_load_data_field(0, 5, 1)?;
                self.emit_store_var_num(0, name)?;
            }
            self.emit_branch(done_label);
            self.place_label(default_label);
            store_default(self)?;
            self.place_label(done_label);
            // pos++
            self.emit_load_private_num(3, self.data_pos_offset)?;
            self.emit_add_imm(3, 3, 1)?;
            self.emit_store_private_num(3, self.data_pos_offset)?;
        }
        Ok(())
    }

    fn emit_restore(&mut self, target: &Option<Expr>) -> Result<()> {
        match target {
            None => {
                self.emit_imm(0, 0)?;
                self.emit_store_private_num(0, self.data_pos_offset)
            }
            Some(expr) => {
                self.emit_expr(expr, 0)?;
                let Some(table_offset) = self.data_table_offset else {
                    self.emit_imm(0, 0)?;
                    return self.emit_store_private_num(0, self.data_pos_offset);
                };
                if self.data_count == 0 {
                    self.emit_imm(0, 0)?;
                    return self.emit_store_private_num(0, self.data_pos_offset);
                }
                self.emit_move(9, 0)?; // target line
                self.emit_imm(3, 0)?; // i
                let loop_label = self.new_label();
                let found_label = self.new_label();
                let end_label = self.new_label();
                let done_label = self.new_label();
                self.emit_adr(10, table_offset);
                self.place_label(loop_label);
                self.emit_imm(4, self.data_count as i64)?;
                self.emit_cmp_reg(3, 4);
                self.emit_bcond_label(0xA, end_label); // ge => exhausted
                self.emit_data_entry_addr(3, 5, 10)?;
                self.emit_load_data_field(0, 5, 0)?;
                self.emit_cmp_reg(0, 9);
                self.emit_bcond_label(0xA, found_label); // ge => first line >= target
                self.emit_add_imm(3, 3, 1)?;
                self.emit_branch(loop_label);
                self.place_label(found_label);
                self.emit_store_private_num(3, self.data_pos_offset)?;
                self.emit_branch(done_label);
                self.place_label(end_label);
                self.emit_imm(0, self.data_count as i64)?;
                self.emit_store_private_num(0, self.data_pos_offset)?;
                self.place_label(done_label);
                Ok(())
            }
        }
    }

    fn emit_input(&mut self, names: &[String]) -> Result<()> {
        // Read one line per name from stdin (Linux read syscall, or PL011
        // UART RX polling on baremetal), one byte at a time so piped input is
        // consumed exactly line by line. Bytes are stored up to 255 in a
        // per-target .data buffer; the rest of the line is consumed and
        // discarded. A trailing carriage return is stripped. EOF/error (Linux
        // only; baremetal RX polls until a byte arrives) yields an empty line
        // (string "") or VAL("") == 0 (numeric), matching native
        // READ-past-end behaviour rather than hosted errors.
        const BUFFER_LEN: usize = 256;
        const MAX_STORED: i64 = 255;
        for name in names {
            let is_str = name.ends_with('$');
            let buffer_offset = self.data.len();
            self.data.extend_from_slice(&[0; BUFFER_LEN]);
            let scratch_offset = buffer_offset + BUFFER_LEN - 1;

            let loop_label = self.new_label();
            let done_label = self.new_label();
            let skip_store = self.new_label();
            let strip_done = self.new_label();

            self.emit_adr(3, buffer_offset); // buffer base
            self.emit_adr(9, scratch_offset); // 1-byte read scratch
            self.emit_imm(4, 0)?; // stored length
            if self.baremetal {
                self.emit_imm(10, 0x0900_0018)?; // UARTFR
                self.emit_imm(11, 0x0900_0000)?; // UARTDR
                self.emit_imm(12, 16)?; // RXFE mask (survives the store path)
            }
            self.place_label(loop_label);
            if self.baremetal {
                let poll_label = self.new_label();
                self.place_label(poll_label);
                self.emit_load_base(6, 10)?;
                match self.mode {
                    ArmMode::Arm64 => {
                        self.emit_word(0x8A00_0000 | (12 << 16) | (6 << 5) | 6, "and x6, x6, x12")
                    }
                    ArmMode::Arm32 => {
                        self.emit_word(0xE000_0000 | (6 << 16) | (6 << 12) | 12, "and r6, r6, r12")
                    }
                }
                self.emit_cmp_imm(6, 0);
                self.emit_bcond_label(1, poll_label); // ne => RX FIFO empty, wait
                self.emit_load_base(6, 11)?; // UARTDR (byte + error flags)
                self.emit_imm(9, 255)?;
                match self.mode {
                    ArmMode::Arm64 => {
                        self.emit_word(0x8A00_0000 | (9 << 16) | (6 << 5) | 6, "and x6, x6, x9")
                    }
                    ArmMode::Arm32 => {
                        self.emit_word(0xE000_0000 | (6 << 16) | (6 << 12) | 9, "and r6, r6, r9")
                    }
                }
            } else {
                self.emit_imm(0, 0)?; // fd 0
                self.emit_move(1, 9)?; // buf = scratch
                self.emit_imm(2, 1)?; // len 1
                match self.mode {
                    ArmMode::Arm64 => {
                        self.emit_imm(8, 63)?; // SYS_read
                        self.emit_word(0xD400_0001, "svc #0");
                    }
                    ArmMode::Arm32 => {
                        self.emit_imm(7, 3)?; // SYS_read
                        self.emit_word(0xEF00_0000, "svc #0");
                    }
                }
                self.emit_cmp_imm(0, 0);
                self.emit_bcond_label(0xD, done_label); // le => EOF/error
                match self.mode {
                    ArmMode::Arm64 => self.emit_word(0x3940_0126, "ldrb w6, [x9]"),
                    ArmMode::Arm32 => self.emit_word(0xE5D9_6000, "ldrb r6, [r9]"),
                }
            }
            self.emit_cmp_imm(6, 10); // '\n'
            self.emit_bcond_label(0, done_label); // eq
            self.emit_cmp_imm(4, MAX_STORED as u32);
            self.emit_bcond_label(0xA, skip_store); // ge => consume only
            self.emit_move(7, 3)?;
            self.emit_add_regs(7, 7, 4);
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3900_00E6, "strb w6, [x7]"),
                ArmMode::Arm32 => self.emit_word(0xE5C7_6000, "strb r6, [r7]"),
            }
            self.emit_add_imm(4, 4, 1)?;
            self.place_label(skip_store);
            self.emit_branch(loop_label);

            self.place_label(done_label);
            // Strip one trailing '\r' if present.
            self.emit_cmp_imm(4, 0);
            self.emit_bcond_label(0, strip_done); // eq => empty
            self.emit_move(7, 3)?;
            self.emit_add_regs(7, 7, 4);
            self.emit_sub_imm(7, 7, 1)?;
            match self.mode {
                ArmMode::Arm64 => self.emit_word(0x3940_00E6, "ldrb w6, [x7]"),
                ArmMode::Arm32 => self.emit_word(0xE5D7_6000, "ldrb r6, [r7]"),
            }
            self.emit_cmp_imm(6, 13); // '\r'
            self.emit_bcond_label(1, strip_done); // ne
            self.emit_sub_imm(4, 4, 1)?;
            self.place_label(strip_done);

            self.emit_move(1, 3)?; // ptr
            self.emit_move(2, 4)?; // len
            if is_str {
                self.emit_store_string_var(name, 1, 2)?;
            } else {
                self.emit_val_regs(0)?;
                self.emit_store_var_num(0, name)?;
            }
        }
        Ok(())
    }

    fn emit_load(&mut self, reg: u32, slot: usize) -> Result<()> {
        let offset = (slot * 8) as u32;
        match self.mode {
            ArmMode::Arm64 => {
                let word = 0xF940_0000 | ((offset / 8) << 10) | (31 << 5) | reg;
                self.emit_word(word, format!("ldr x{}, [sp, #{}]", reg, offset));
            }
            ArmMode::Arm32 => {
                let offset = (slot * 4) as u32;
                let word = 0xE59D_0000 | (reg << 12) | offset;
                self.emit_word(word, format!("ldr r{}, [sp, #{}]", reg, offset));
            }
        }
        Ok(())
    }

    fn emit_store(&mut self, reg: u32, slot: usize) -> Result<()> {
        let offset = (slot * 8) as u32;
        match self.mode {
            ArmMode::Arm64 => {
                let word = 0xF900_0000 | ((offset / 8) << 10) | (31 << 5) | reg;
                self.emit_word(word, format!("str x{}, [sp, #{}]", reg, offset));
            }
            ArmMode::Arm32 => {
                let offset = (slot * 4) as u32;
                let word = 0xE58D_0000 | (reg << 12) | offset;
                self.emit_word(word, format!("str r{}, [sp, #{}]", reg, offset));
            }
        }
        Ok(())
    }

    fn emit_imm(&mut self, reg: u32, value: i64) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                let value = value as u64;
                for chunk in 0..4 {
                    let imm = ((value >> (chunk * 16)) & 0xFFFF) as u32;
                    if chunk > 0 && imm == 0 {
                        continue;
                    }
                    let base = if chunk == 0 { 0xD280_0000 } else { 0xF280_0000 };
                    let word = base | ((chunk as u32) << 21) | (imm << 5) | reg;
                    let text = if chunk == 0 {
                        format!("movz x{}, #{}", reg, imm)
                    } else {
                        format!("movk x{}, #{}, lsl #{}", reg, imm, chunk * 16)
                    };
                    self.emit_word(word, text);
                }
            }
            ArmMode::Arm32 => {
                let value = value as u32;
                let low = value & 0xFFFF;
                let word = 0xE300_0000 | (((low >> 12) & 0xF) << 16) | (reg << 12) | (low & 0xFFF);
                self.emit_word(word, format!("movw r{}, #{}", reg, low));
                let high = (value >> 16) & 0xFFFF;
                if high != 0 {
                    let word =
                        0xE340_0000 | (((high >> 12) & 0xF) << 16) | (reg << 12) | (high & 0xFFF);
                    self.emit_word(word, format!("movt r{}, #{}", reg, high));
                }
            }
        }
        Ok(())
    }
}

pub fn backend_policy() -> &'static str {
    "ARM32/ARM64: native compiler; other CPUs: emulation only"
}

pub fn compile_program(source: &str, mode: ArmMode) -> Result<Emitted> {
    let program = parse_program(source)?;
    compile_native_program(&program, mode)
}

pub fn link_elf(code: &Emitted) -> Result<Vec<u8>> {
    link_elf_with_base(code, 0x400000)
}

pub fn link_baremetal_elf(code: &Emitted) -> Result<Vec<u8>> {
    // QEMU virt RAM base; the entry stack pointer is initialised by the
    // emitted prologue (see compile_native_program_inner).
    link_elf_with_base(code, 0x4000_0000)
}

fn link_elf_with_base(code: &Emitted, base: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let ehsize: u16 = match code.mode {
        ArmMode::Arm64 => 64,
        ArmMode::Arm32 => 52,
    };
    let phentsize: u16 = match code.mode {
        ArmMode::Arm64 => 56,
        ArmMode::Arm32 => 32,
    };
    let phoff = ehsize as u64;
    let hdr_len = phoff + phentsize as u64;
    let entry = base + hdr_len;
    let filesz = hdr_len + code.bytes.len() as u64;
    let memsz = filesz;
    match code.mode {
        ArmMode::Arm64 => {
            data.extend_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0]);
            data.extend_from_slice(&[0; 8]);
            data.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
            data.extend_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
            data.extend_from_slice(&1u32.to_le_bytes());
            data.extend_from_slice(&entry.to_le_bytes());
            data.extend_from_slice(&phoff.to_le_bytes());
            data.extend_from_slice(&0u64.to_le_bytes()); // shoff
            data.extend_from_slice(&0u32.to_le_bytes()); // flags
            data.extend_from_slice(&ehsize.to_le_bytes());
            data.extend_from_slice(&phentsize.to_le_bytes());
            data.extend_from_slice(&1u16.to_le_bytes()); // phnum
            data.extend_from_slice(&0u16.to_le_bytes()); // shentsize
            data.extend_from_slice(&0u16.to_le_bytes()); // shnum
            data.extend_from_slice(&0u16.to_le_bytes()); // shstrndx
                                                         // program header
            data.extend_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            data.extend_from_slice(&7u32.to_le_bytes()); // PF_RWX (simple)
            data.extend_from_slice(&0u64.to_le_bytes()); // offset
            data.extend_from_slice(&base.to_le_bytes()); // vaddr
            data.extend_from_slice(&base.to_le_bytes()); // paddr
            data.extend_from_slice(&filesz.to_le_bytes());
            data.extend_from_slice(&memsz.to_le_bytes());
            data.extend_from_slice(&0x1000u64.to_le_bytes()); // align
        }
        ArmMode::Arm32 => {
            data.extend_from_slice(&[0x7f, b'E', b'L', b'F', 1, 1, 1, 0]);
            data.extend_from_slice(&[0; 8]);
            data.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
            data.extend_from_slice(&40u16.to_le_bytes()); // EM_ARM
            data.extend_from_slice(&1u32.to_le_bytes());
            data.extend_from_slice(&(entry as u32).to_le_bytes());
            data.extend_from_slice(&(phoff as u32).to_le_bytes());
            data.extend_from_slice(&0u32.to_le_bytes()); // shoff
            data.extend_from_slice(&0x5000200u32.to_le_bytes()); // flags EABI5
            data.extend_from_slice(&ehsize.to_le_bytes());
            data.extend_from_slice(&phentsize.to_le_bytes());
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            // program header
            data.extend_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            data.extend_from_slice(&0u32.to_le_bytes()); // offset
            data.extend_from_slice(&(base as u32).to_le_bytes());
            data.extend_from_slice(&(base as u32).to_le_bytes());
            data.extend_from_slice(&(filesz as u32).to_le_bytes());
            data.extend_from_slice(&(memsz as u32).to_le_bytes());
            data.extend_from_slice(&7u32.to_le_bytes()); // flags
            data.extend_from_slice(&0x1000u32.to_le_bytes()); // align
        }
    }
    if data.len() as u64 != hdr_len {
        return Err(BasicError::new("ARM compiler: ELF header size mismatch"));
    }
    data.extend_from_slice(&code.bytes);
    Ok(data)
}

pub fn compile_program_elf(source: &str, mode: ArmMode) -> Result<Vec<u8>> {
    let program = parse_program(source)?;
    let code = compile_native_program_inner(&program, mode, true, false)?;
    link_elf(&code)
}

pub fn compile_program_baremetal_elf(source: &str, mode: ArmMode) -> Result<Vec<u8>> {
    let program = parse_program(source)?;
    let code = compile_native_program_inner(&program, mode, true, true)?;
    link_baremetal_elf(&code)
}

pub fn compile_native_program(program: &Program, mode: ArmMode) -> Result<Emitted> {
    compile_native_program_inner(program, mode, false, false)
}

fn native_data_parse_leading_int(text: &str, arm32: bool) -> i64 {
    // Compile-time numeric representation of a string datum: optional leading
    // spaces, sign, and digit prefix (mirrors native VAL); no digits yields 0.
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() && (bytes[index] == b' ' || bytes[index] == b'\t') {
        index += 1;
    }
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let mut value: i128 = 0;
    let mut any_digit = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        any_digit = true;
        value = value
            .saturating_mul(10)
            .saturating_add((bytes[index] - b'0') as i128);
        if value > (i64::MAX as i128) + 1 {
            value = i64::MAX as i128 + 1;
        }
        index += 1;
    }
    if !any_digit {
        return 0;
    }
    let signed = if negative { -value } else { value };
    if arm32 {
        signed.clamp(i32::MIN as i128, i32::MAX as i128) as i64
    } else {
        signed.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }
}

fn native_write_data_slot(data: &mut [u8], at: usize, value: u64, slot_size: usize) {
    let bytes = value.to_le_bytes();
    data[at..at + slot_size].copy_from_slice(&bytes[..slot_size]);
}

fn build_native_data_table(c: &mut Compiler, program: &Program) -> Result<()> {
    let slot_size = if c.mode == ArmMode::Arm64 { 8 } else { 4 };
    let arm32 = c.mode == ArmMode::Arm32;
    // Each entry carries both representations so READ needs no runtime conversion:
    // fields are line, numeric value, string offset relative to table, string len.
    let mut entries: Vec<(u32, i64, String)> = Vec::new();
    for line in &program.lines {
        for stmt in line.statements.iter() {
            if let Stmt::Data(values) = stmt {
                for value in values {
                    let (num, text) = match value {
                        Expr::Number(n) => {
                            if n.fract() != 0.0 {
                                return Err(BasicError::new(
                                    "ARM compiler: DATA numeric values must be integers",
                                ));
                            }
                            let num = if arm32 { *n as i32 as i64 } else { *n as i64 };
                            (num, num.to_string())
                        }
                        Expr::Str(s) => (native_data_parse_leading_int(s, arm32), s.clone()),
                        _ => (0, String::new()),
                    };
                    entries.push((line.number, num, text));
                }
            }
        }
    }
    // Shared position cell (always allocated so RESTORE has somewhere to write).
    let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
    c.data.extend_from_slice(&vec![0; pad]);
    c.data_pos_offset = c.data.len();
    c.data.extend_from_slice(&vec![0; slot_size]);
    c.data_count = entries.len();
    if entries.is_empty() {
        c.data_table_offset = None;
        return Ok(());
    }
    let stride = slot_size * 4;
    let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
    c.data.extend_from_slice(&vec![0; pad]);
    let table_offset = c.data.len();
    c.data_table_offset = Some(table_offset);
    c.data.extend_from_slice(&vec![0; entries.len() * stride]);
    for (index, (line_number, num, text)) in entries.iter().enumerate() {
        let entry_at = table_offset + index * stride;
        let str_offset = c.data.len();
        c.data.extend_from_slice(text.as_bytes());
        let rel_offset = (str_offset - table_offset) as u64;
        native_write_data_slot(&mut c.data, entry_at, *line_number as u64, slot_size);
        native_write_data_slot(&mut c.data, entry_at + slot_size, *num as u64, slot_size);
        native_write_data_slot(&mut c.data, entry_at + slot_size * 2, rel_offset, slot_size);
        native_write_data_slot(
            &mut c.data,
            entry_at + slot_size * 3,
            text.len() as u64,
            slot_size,
        );
    }
    Ok(())
}

fn compile_native_program_inner(
    program: &Program,
    mode: ArmMode,
    bare_elf: bool,
    baremetal: bool,
) -> Result<Emitted> {
    let mut slots = HashMap::new();
    let mut arrays = HashMap::new();
    let mut next_slot = 0usize;
    let mut last_numeric = None;
    let mut c_str_slots = HashMap::new();
    let mut scan = 0usize;
    while scan < program.lines.len() {
        let line = &program.lines[scan];
        let mut skip_to = None;
        for stmt in line.statements.iter() {
            if matches!(stmt, Stmt::Def { .. }) {
                skip_to = Some(find_native_def_end(program, scan) + 1);
                break;
            }
            collect_native_slots(
                stmt,
                &mut slots,
                &mut arrays,
                &mut next_slot,
                &mut last_numeric,
                &mut c_str_slots,
            )?;
        }
        scan = skip_to.unwrap_or(scan + 1);
    }
    let slots_len = next_slot;
    let mut c = Compiler {
        mode,
        bytes: Vec::new(),
        asm: Vec::new(),
        slots,
        labels: HashMap::new(),
        next_label: 0,
        fixups: Vec::new(),
        functions: HashMap::new(),
        procedures: HashMap::new(),
        private_slots: HashMap::new(),
        private_str_slots: HashMap::new(),
        allocated_string_fns: std::collections::HashSet::new(),
        return_label: None,
        temp_base: slots_len,
        temp_cursor: 0,
        arrays,
        next_slot: slots_len,
        data: vec![0],
        data_fixups: Vec::new(),
        str_slots: c_str_slots,
        data_table_offset: None,
        data_count: 0,
        data_pos_offset: 0,
        line_labels: HashMap::new(),
        done_label: None,
        gosub_stack_offset: None,
        gosub_sp_offset: 0,
        global_num_slots: HashMap::new(),
        global_str_slots: HashMap::new(),
        output_fd_offset: None,
        channel_table_offset: None,
        channel_next_offset: 0,
        error_state_offset: None,
        error_handler: None,
        error_handler_prev: None,
        asm_cave_offset: None,
        data_addr_fixups: Vec::new(),
        current_line: 0,
        rng_state_offset: None,
        baremetal,
        string_arena_offset: None,
        string_arena_cur_offset: 0,
    };
    let done_label = c.new_label();
    c.done_label = Some(done_label);
    // Allocate the output-fd cell up front so later lazy allocations cannot
    // interleave with string literal data appended during range emission.
    c.ensure_output_fd();
    // REPORT$ starts empty: ptr to the reserved zero byte at data+0, len 0.
    let report_base = c.ensure_error_cells();
    {
        let slot_size = if mode == ArmMode::Arm64 { 8 } else { 4 };
        c.emit_adr(1, 0);
        c.emit_imm(2, 0)?;
        c.emit_store_private_pair(1, 2, report_base + slot_size * 2)?;
    }
    let slot_count = c.next_slot as u32 + 16;
    let frame = match mode {
        ArmMode::Arm64 => slot_count * 8,
        ArmMode::Arm32 => slot_count * 4,
    };
    if baremetal {
        // QEMU virt RAM is 128 MiB at 0x4000_0000; grow the stack from its top.
        match mode {
            ArmMode::Arm64 => {
                c.emit_imm(0, 0x4800_0000)?;
                c.emit_word(0x9100_001F, "mov sp, x0");
            }
            ArmMode::Arm32 => {
                c.emit_imm(13, 0x4800_0000)?;
            }
        }
        // Initialise the string arena bump cursor to the arena base.
        let (arena_cursor, arena_base) = c.ensure_string_arena();
        c.emit_adr(0, arena_base);
        c.emit_store_private_num(0, arena_cursor)?;
    }
    match mode {
        ArmMode::Arm64 => c.emit_word(
            0xD100_03FF | ((frame & 0xFFF) << 10),
            format!("sub sp, sp, #{}", frame),
        ),
        ArmMode::Arm32 => c.emit_word(
            0xE24D_D000 | (frame & 0xFFF),
            format!("sub sp, sp, #{}", frame),
        ),
    }

    // Promote top-level scalar/string variables to shared .data cells so
    // PROC/FN bodies observe and mutate the same storage as the main program.
    // Frame slot numbers are left as unused holes (array bases unaffected);
    // resolution order everywhere is PRIVATE, then frame (params/LOCALs and
    // unit-local vars), then these globals.
    {
        let slot_size = if mode == ArmMode::Arm64 { 8 } else { 4 };
        // Candidate globals are top-level variables plus variables assigned
        // inside DEF bodies (excluding that unit's params/LOCALs/PRIVATEs), so
        // a PROC can create a global later observed by the main program.
        let mut num_keys: Vec<String> = c.slots.keys().cloned().collect();
        let mut str_keys: Vec<String> = c.str_slots.keys().cloned().collect();
        for (index, line) in program.lines.iter().enumerate() {
            for stmt in line.statements.iter() {
                let Stmt::Def { params, .. } = stmt else {
                    continue;
                };
                let end = find_native_def_end(program, index);
                let mut fn_slots: HashMap<String, usize> = HashMap::new();
                let mut fn_str_slots: HashMap<String, usize> = HashMap::new();
                let mut fn_arrays: HashMap<String, ArraySlot> = HashMap::new();
                let mut fn_next_slot = 0usize;
                let mut fn_last: Option<String> = None;
                let mut excluded_names: Vec<String> = params.clone();
                for body_line in program
                    .lines
                    .iter()
                    .take(end.min(program.lines.len()))
                    .skip(index + 1)
                {
                    for body_stmt in body_line.statements.iter() {
                        match body_stmt {
                            Stmt::Local(names) | Stmt::Private(names) => {
                                excluded_names.extend(names.clone());
                            }
                            _ => {}
                        }
                        collect_native_slots(
                            body_stmt,
                            &mut fn_slots,
                            &mut fn_arrays,
                            &mut fn_next_slot,
                            &mut fn_last,
                            &mut fn_str_slots,
                        )?;
                    }
                }
                let excluded =
                    |key: &str| excluded_names.iter().any(|n| n.eq_ignore_ascii_case(key));
                for key in fn_slots.keys() {
                    if !excluded(key) {
                        num_keys.push(key.clone());
                    }
                }
                for key in fn_str_slots.keys() {
                    if !excluded(key) {
                        str_keys.push(key.clone());
                    }
                }
            }
        }
        num_keys.sort();
        num_keys.dedup();
        str_keys.sort();
        str_keys.dedup();
        for key in &num_keys {
            let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
            c.data.extend_from_slice(&vec![0; pad]);
            let offset = c.data.len();
            c.data.extend_from_slice(&vec![0; slot_size]);
            c.global_num_slots.insert(key.clone(), offset);
        }
        let mut str_offsets: Vec<usize> = Vec::new();
        for key in &str_keys {
            let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
            c.data.extend_from_slice(&vec![0; pad]);
            let offset = c.data.len();
            c.data.extend_from_slice(&vec![0; slot_size * 2]);
            c.global_str_slots.insert(key.clone(), offset);
            str_offsets.push(offset);
        }
        c.slots.clear();
        c.str_slots.clear();
        for offset in str_offsets {
            c.emit_adr(1, 0);
            c.emit_imm(2, 0)?;
            c.emit_store_private_pair(1, 2, offset)?;
        }
    }

    // Promote top-level arrays to shared .data storage so PROC/FN bodies can
    // index the same arrays. Frame arrays collected inside a DEF (with
    // data_offset None) remain frame-scoped.
    {
        let slot_size = if mode == ArmMode::Arm64 { 8 } else { 4 };
        let mut array_keys: Vec<String> = c.arrays.keys().cloned().collect();
        array_keys.sort();
        let mut string_inits: Vec<(usize, usize)> = Vec::new();
        for key in &array_keys {
            let mut array = *c.arrays.get(key).unwrap();
            let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
            c.data.extend_from_slice(&vec![0; pad]);
            let offset = c.data.len();
            c.data.extend_from_slice(&vec![0; array.len * slot_size]);
            array.data_offset = Some(offset);
            c.arrays.insert(key.clone(), array);
            if key.ends_with('$') {
                string_inits.push((offset, array.len / 2));
            }
        }
        for (offset, count) in string_inits {
            if count == 0 {
                continue;
            }
            let loop_label = c.new_label();
            let done_label = c.new_label();
            c.emit_adr(3, offset);
            c.emit_imm(4, count as i64)?;
            c.emit_imm(5, 0)?;
            c.place_label(loop_label);
            c.emit_cmp_reg(5, 4);
            c.emit_bcond_label(0xA, done_label); // ge => all elements initialised
            c.emit_adr(1, 0);
            c.emit_store_base(1, 3)?;
            c.emit_add_imm(3, 3, slot_size as u32)?;
            c.emit_imm(2, 0)?;
            c.emit_store_base(2, 3)?;
            c.emit_add_imm(3, 3, slot_size as u32)?;
            c.emit_add_imm(5, 5, 1)?;
            c.emit_branch(loop_label);
            c.place_label(done_label);
        }
    }

    build_native_data_table(&mut c, program)?;

    // Record string FNs whose returned value is newly allocated.
    let mut allocated_return_candidates: Vec<(String, Vec<Expr>)> = Vec::new();
    let mut scan = 0usize;
    while scan < program.lines.len() {
        let line = &program.lines[scan];
        let mut skip_to = None;
        for stmt in line.statements.iter() {
            if let Stmt::Def {
                name,
                is_fn: true,
                inline,
                ..
            } = stmt
            {
                let end = find_native_def_end(program, scan);
                let key = Compiler::string_fn_key(name);
                if key.ends_with('$') {
                    // Make string-FN names visible while analyzing recursive return graphs.
                    c.functions.entry(key.clone()).or_insert(0);
                    let return_exprs = if let Some(expr) = inline {
                        vec![expr.clone()]
                    } else {
                        let mut return_exprs = Vec::new();
                        for return_line in program
                            .lines
                            .iter()
                            .take(end.min(program.lines.len()))
                            .skip(scan + 1)
                        {
                            collect_native_return_values(
                                &return_line.statements,
                                &mut return_exprs,
                            );
                        }
                        return_exprs
                    };
                    if !return_exprs.is_empty() {
                        allocated_return_candidates.push((key, return_exprs));
                    }
                }
                skip_to = Some(end + 1);
                break;
            }
        }
        scan = skip_to.unwrap_or(scan + 1);
    }

    let mut changed = true;
    while changed {
        changed = false;
        for (key, return_exprs) in &allocated_return_candidates {
            if !c.allocated_string_fns.contains(key)
                && !return_exprs.is_empty()
                && return_exprs
                    .iter()
                    .all(|expr| c.is_allocated_string_expr(expr))
            {
                c.allocated_string_fns.insert(key.clone());
                changed = true;
            }
        }
    }

    let mut definitions = Vec::new();
    for (index, line) in program.lines.iter().enumerate() {
        for stmt in line.statements.iter() {
            if let Stmt::Def {
                name,
                params,
                is_fn,
                body,
                ..
            } = stmt
            {
                if !body.is_empty() {
                    return Err(BasicError::new(
                        "ARM compiler: DEF with same-line body not native yet",
                    ));
                }
                let end = find_native_def_end(program, index);
                let label = c.new_label();
                if *is_fn {
                    c.functions.insert(name.to_ascii_uppercase(), label);
                } else {
                    c.procedures.insert(name.to_ascii_uppercase(), label);
                }
                let ret_params = if let Stmt::Def { ret_params, .. } = stmt {
                    ret_params.clone()
                } else {
                    Vec::new()
                };
                definitions.push((
                    *is_fn,
                    name.clone(),
                    label,
                    index,
                    end,
                    params.clone(),
                    ret_params,
                ));
            }
        }
    }

    compile_native_range(&mut c, program, 0, program.lines.len())?;
    if let Some(done_label) = c.done_label {
        c.place_label(done_label);
    }
    if let Some(name) = last_numeric {
        c.emit_load_var_num(0, &name)?;
    } else {
        c.emit_imm(0, 0)?;
    }
    match mode {
        ArmMode::Arm64 => {
            c.emit_word(
                0x9100_03FF | ((frame & 0xFFF) << 10),
                format!("add sp, sp, #{}", frame),
            );
            if baremetal {
                // SYS_EXIT_EXTENDED with {ADP_Stopped_ApplicationExit, 0}
                let exit_struct_offset = c.data.len();
                c.data.extend_from_slice(&0x20026u64.to_le_bytes());
                c.data.extend_from_slice(&0u64.to_le_bytes());
                c.emit_imm(0, 0x20)?;
                c.emit_adr(1, exit_struct_offset);
                c.emit_word(0xD45E_0000, "hlt #0xf000");
                c.emit_word(0x1400_0000, "b .");
            } else if bare_elf {
                c.emit_imm(0, 0)?;
                c.emit_imm(8, 93)?;
                c.emit_word(0xD400_0001, "svc #0");
            } else {
                c.emit_word(0xD65F_03C0, "ret");
            }
        }
        ArmMode::Arm32 => {
            c.emit_word(
                0xE28D_D000 | (frame & 0xFFF),
                format!("add sp, sp, #{}", frame),
            );
            if baremetal {
                c.emit_imm(0, 0x18)?;
                c.emit_imm(1, 0)?;
                c.emit_word(0xEF12_3456, "svc semihosting");
                c.emit_word(0xEAFF_FFFE, "b .");
            } else if bare_elf {
                c.emit_imm(0, 0)?;
                c.emit_imm(7, 1)?;
                c.emit_word(0xEF00_0000, "svc #0");
            } else {
                c.emit_word(0xE12F_FF1E, "bx lr");
            }
        }
    }
    for (_is_fn, _name, label, start, end, params, ret_params) in definitions {
        compile_native_function(&mut c, program, label, start, end, &params, &ret_params)?;
    }
    c.patch_labels()?;
    c.patch_data()?;
    Ok(Emitted {
        mode,
        bytes: c.bytes,
        asm: c.asm,
    })
}

fn compile_native_stmt(c: &mut Compiler, stmt: &Stmt) -> Result<()> {
    match stmt {
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && !name.ends_with('$') => {
            c.emit_expr(value, 0)?;
            c.emit_store_var_num(0, name)?;
            Ok(())
        }
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && name.ends_with('$') => {
            let key = name.to_ascii_uppercase();
            let _ = key;
            c.emit_string_value_to(value, 1, 2)?;
            c.emit_store_string_var(name, 1, 2)?;
            Ok(())
        }
        Stmt::Assign {
            name,
            indices,
            value,
        } if !indices.is_empty() && indices.len() <= 2 => {
            if name.ends_with('$') {
                c.emit_array_store_string(name, indices, value)?;
            } else {
                c.emit_array_store(name, indices, value)?;
            }
            Ok(())
        }
        Stmt::Print { items, newline } => {
            c.emit_print(items, *newline)?;
            Ok(())
        }
        Stmt::Local(_) | Stmt::Private(_) => Ok(()),
        Stmt::SwapArray {
            left_name,
            left_indices,
            right_name,
            right_indices,
        } => {
            c.emit_array_swap(left_name, left_indices, right_name, right_indices)?;
            Ok(())
        }
        Stmt::Swap(left, right) => {
            let left_key = left.to_ascii_uppercase();
            let right_key = right.to_ascii_uppercase();
            if left_key.ends_with('$') != right_key.ends_with('$') {
                return Err(BasicError::new("ARM compiler: SWAP type mismatch"));
            }
            let left_is_array = c.arrays.contains_key(&left_key);
            let right_is_array = c.arrays.contains_key(&right_key);
            if left_is_array || right_is_array {
                if !left_is_array || !right_is_array {
                    return Err(BasicError::new("ARM compiler: SWAP array type mismatch"));
                }
                let a = *c.arrays.get(&left_key).unwrap();
                let b = *c.arrays.get(&right_key).unwrap();
                if a.len != b.len {
                    return Err(BasicError::new("ARM compiler: SWAP array size mismatch"));
                }
                // Unroll scalar-slot swaps; elementwise in-place swaps need no extra array.
                for offset in 0..a.len {
                    c.emit_load_array_slot(0, &a, offset)?;
                    c.emit_load_array_slot(1, &b, offset)?;
                    c.emit_store_array_slot(1, &a, offset)?;
                    c.emit_store_array_slot(0, &b, offset)?;
                }
                return Ok(());
            }
            if left_key.ends_with('$') {
                enum StringSlot {
                    Frame(usize),
                    Private(usize),
                }
                let find_slot = |key: &str| -> Result<StringSlot> {
                    if let Some(offset) = c.private_str_slots.get(key).copied() {
                        Ok(StringSlot::Private(offset))
                    } else if let Some(slot) = c.str_slots.get(key).copied() {
                        Ok(StringSlot::Frame(slot))
                    } else if let Some(offset) = c.global_str_slots.get(key).copied() {
                        Ok(StringSlot::Private(offset))
                    } else {
                        Err(BasicError::new("ARM compiler: SWAP string var"))
                    }
                };
                let load_pair = |c: &mut Compiler, slot: &StringSlot, ptr: u32, len: u32| match slot
                {
                    StringSlot::Frame(slot) => {
                        c.emit_load(ptr, *slot)?;
                        c.emit_load(len, *slot + 1)?;
                        Ok(())
                    }
                    StringSlot::Private(offset) => c.emit_load_private_pair(ptr, len, *offset),
                };
                let store_pair =
                    |c: &mut Compiler, slot: &StringSlot, ptr: u32, len: u32| match slot {
                        StringSlot::Frame(slot) => {
                            c.emit_store(ptr, *slot)?;
                            c.emit_store(len, *slot + 1)?;
                            Ok(())
                        }
                        StringSlot::Private(offset) => c.emit_store_private_pair(ptr, len, *offset),
                    };
                let a = find_slot(&left_key)?;
                let b = find_slot(&right_key)?;
                load_pair(c, &a, 0, 1)?;
                load_pair(c, &b, 2, 3)?;
                store_pair(c, &a, 2, 3)?;
                store_pair(c, &b, 0, 1)?;
            } else {
                enum NumericSlot {
                    Frame(usize),
                    Private(usize),
                }
                let find_slot = |key: &str| -> Result<NumericSlot> {
                    if let Some(offset) = c.private_slots.get(key).copied() {
                        Ok(NumericSlot::Private(offset))
                    } else if let Some(slot) = c.slots.get(key).copied() {
                        Ok(NumericSlot::Frame(slot))
                    } else if let Some(offset) = c.global_num_slots.get(key).copied() {
                        Ok(NumericSlot::Private(offset))
                    } else {
                        Err(BasicError::new("ARM compiler: SWAP numeric var"))
                    }
                };
                let load_num = |c: &mut Compiler, slot: &NumericSlot, reg: u32| match slot {
                    NumericSlot::Frame(slot) => c.emit_load(reg, *slot),
                    NumericSlot::Private(offset) => c.emit_load_private_num(reg, *offset),
                };
                let store_num = |c: &mut Compiler, slot: &NumericSlot, reg: u32| match slot {
                    NumericSlot::Frame(slot) => c.emit_store(reg, *slot),
                    NumericSlot::Private(offset) => c.emit_store_private_num(reg, *offset),
                };
                let a = find_slot(&left_key)?;
                let b = find_slot(&right_key)?;
                load_num(c, &a, 0)?;
                load_num(c, &b, 1)?;
                store_num(c, &b, 0)?; // store swapped left -> b uses output from a in reg0
                store_num(c, &a, 1)?;
                // The two stores above intentionally mirror frame swap; verify private reg preservation below.
            }
            Ok(())
        }

        Stmt::Dim(_) | Stmt::Data(_) | Stmt::Nop => Ok(()),
        Stmt::Goto(line) => {
            let label = c.line_label(*line);
            c.emit_branch(label);
            Ok(())
        }
        Stmt::Gosub(line) => c.emit_gosub(*line),
        Stmt::Return => {
            if let Some(label) = c.return_label {
                c.emit_branch(label);
                Ok(())
            } else {
                c.emit_gosub_return()
            }
        }
        Stmt::End | Stmt::Stop => {
            if let Some(label) = c.return_label {
                c.emit_branch_default_return(label)
            } else if let Some(label) = c.done_label {
                c.emit_branch(label);
                Ok(())
            } else {
                Ok(())
            }
        }
        Stmt::Read(names) => c.emit_read(names),
        Stmt::Input(items) => {
            // Native INPUT reads one line per variable; prompts and
            // array-element targets are not modelled natively.
            if items.iter().any(|(_, _, indices)| !indices.is_empty()) {
                return Err(BasicError::new(
                    "ARM compiler: INPUT array element not native yet",
                ));
            }
            let names: Vec<String> = items.iter().map(|(_, name, _)| name.clone()).collect();
            c.emit_input(&names)
        }
        Stmt::PrintHash {
            channel,
            items,
            newline,
        } => c.emit_print_hash(channel, items, *newline),
        Stmt::InputHash { channel, names } => {
            if names.iter().any(|(_, indices)| !indices.is_empty()) {
                return Err(BasicError::new(
                    "ARM compiler: INPUT# array element not native yet",
                ));
            }
            let plain: Vec<String> = names.iter().map(|(name, _)| name.clone()).collect();
            c.emit_input_hash(channel, &plain)
        }
        Stmt::CloseHash(channel) => c.emit_close_hash(channel),
        Stmt::OnError { handler, local: _ } => {
            // Native handlers are compile-time: LOCAL is accepted and
            // treated like a global ON ERROR (documented limitation).
            let active_off = c.error_cell(4);
            c.emit_imm(0, 0)?;
            c.emit_store_private_num(0, active_off)?;
            c.error_handler_prev = c.error_handler.clone();
            c.error_handler = Some(handler.clone());
            Ok(())
        }
        Stmt::OnErrorOff => {
            let active_off = c.error_cell(4);
            c.emit_imm(0, 0)?;
            c.emit_store_private_num(0, active_off)?;
            c.error_handler = None;
            Ok(())
        }
        Stmt::RestoreError => {
            let active_off = c.error_cell(4);
            c.emit_imm(0, 0)?;
            c.emit_store_private_num(0, active_off)?;
            c.error_handler = c.error_handler_prev.clone();
            Ok(())
        }
        Stmt::OnDispatch {
            index,
            gosub,
            targets,
        } => c.emit_on_dispatch(index, *gosub, targets),
        Stmt::LineInput { channel, targets } => c.emit_line_input(channel, targets),
        Stmt::ElseWithIf(inner) => match &**inner {
            // Block-form ELSE IF is compiled by the range compiler's
            // IF-chain handling; inline forms delegate here.
            Stmt::IfBlock { .. } => Err(BasicError::new(
                "ARM compiler: ELSE IF block in single statement",
            )),
            other => compile_native_stmt(c, &other.clone()),
        },
        Stmt::Error { code, message } => c.emit_error_stmt(code, message),
        Stmt::Restore(target) => c.emit_restore(target),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let else_label = c.new_label();
            let end_label = c.new_label();
            c.branch_if(cond, else_label, false)?;
            for nested in then_body {
                compile_native_stmt(c, nested)?;
            }
            if !else_body.is_empty() {
                c.emit_branch(end_label);
            }
            c.place_label(else_label);
            for nested in else_body {
                compile_native_stmt(c, nested)?;
            }
            c.place_label(end_label);
            Ok(())
        }
        Stmt::Call(addr) => {
            c.emit_usr_call(addr)?;
            Ok(())
        }
        Stmt::Asm { addr, lines } => c.emit_asm(addr.as_ref(), lines),
        Stmt::DimBytes(defs) => {
            for (name, size_expr) in defs {
                if name.ends_with('$') {
                    return Err(BasicError::new("ARM compiler: Mistake"));
                }
                let size = native_dim_const(size_expr)?;
                if size <= 0 {
                    return Err(BasicError::new("ARM compiler: Bad subscript"));
                }
                while !c.data.len().is_multiple_of(8) {
                    c.data.push(0);
                }
                let storage_offset = c.data.len();
                c.data.resize(storage_offset + size as usize, 0);
                let slot = c.ensure_global_num_slot(name)?;
                c.data_addr_fixups.push((slot, storage_offset));
            }
            Ok(())
        }
        _ => Err(BasicError::new("ARM compiler: statement is not native yet")),
    }
}

fn collect_native_slots(
    stmt: &Stmt,
    slots: &mut HashMap<String, usize>,
    arrays: &mut HashMap<String, ArraySlot>,
    next_slot: &mut usize,
    last_numeric: &mut Option<String>,
    str_slots: &mut HashMap<String, usize>,
) -> Result<()> {
    match stmt {
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && !name.ends_with('$') => {
            let key = name.to_ascii_uppercase();
            if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key.clone()) {
                e.insert(*next_slot);
                *next_slot += 1;
            }
            *last_numeric = Some(key);
            if !matches!(
                value,
                Expr::Number(_)
                    | Expr::Var(_)
                    | Expr::Call(_, _)
                    | Expr::Unary(_, _)
                    | Expr::Binary(_, _, _)
            ) {
                return Err(BasicError::new(
                    "ARM compiler: unsupported assignment expression",
                ));
            }
        }
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && name.ends_with('$') => {
            let key = name.to_ascii_uppercase();
            if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                let base = *next_slot;
                e.insert(base);
                *next_slot += 2; // ptr, len
            }
            let supported_string_assign = matches!(value, Expr::Str(_) | Expr::Var(_))
                || matches!(
                    value,
                    Expr::Call(name, args)
                        if (name.eq_ignore_ascii_case("STR$") && args.len() == 1)
                            || (name.eq_ignore_ascii_case("LEFT$") && args.len() == 2)
                            || (name.eq_ignore_ascii_case("RIGHT$") && args.len() == 2)
                            || (name.eq_ignore_ascii_case("MID$")
                                && (args.len() == 2 || args.len() == 3))
                )
                || matches!(value, Expr::Binary(BinOp::Add, _, _))
                || matches!(value, Expr::Call(name, _) if name.ends_with('$'));
            if !supported_string_assign {
                return Err(BasicError::new(
                    "ARM compiler: only simple string assignment supported",
                ));
            }
        }
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            for nested in then_body.iter().chain(else_body.iter()) {
                collect_native_slots(nested, slots, arrays, next_slot, last_numeric, str_slots)?;
            }
        }
        Stmt::When { body, .. } | Stmt::Otherwise { body } => {
            for nested in body {
                collect_native_slots(nested, slots, arrays, next_slot, last_numeric, str_slots)?;
            }
        }
        Stmt::ElseWithIf(inner) => {
            collect_native_slots(inner, slots, arrays, next_slot, last_numeric, str_slots)?;
        }
        Stmt::LineInput { targets, .. } => {
            for (name, _) in targets {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::For { var, .. } => {
            let next = *next_slot;
            slots.entry(var.to_ascii_uppercase()).or_insert(next);
            *next_slot += 1;
        }
        Stmt::Local(names) => {
            for name in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::InputHash { names, .. } => {
            for (name, _) in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::Read(names) => {
            for name in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::Swap(left, right) => {
            for name in [left, right] {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::Input(items) => {
            for (_, name, _) in items {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key) {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                    e.insert(*next_slot);
                    *next_slot += 1;
                }
            }
        }
        Stmt::DimBytes(defs) => {
            for (name, _) in defs {
                let key = name.to_ascii_uppercase();
                if !key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key) {
                        e.insert(*next_slot);
                        *next_slot += 1;
                    }
                }
            }
        }
        Stmt::Dim(defs) => {
            for (name, dims) in defs {
                let sizes: Vec<usize> = dims
                    .iter()
                    .map(|dim| {
                        let value = native_dim_const(dim)?;
                        if value < 0 {
                            return Err(BasicError::new("ARM compiler: DIM must be constant"));
                        }
                        Ok(value as usize + 1)
                    })
                    .collect::<Result<_>>()?;
                let (size, stride) = match sizes.as_slice() {
                    [n] => (*n, 1),
                    [rows, cols] => (rows * cols, *cols),
                    _ => return Err(BasicError::new("ARM compiler: only 1-D/2-D arrays native")),
                };
                let key = name.to_ascii_uppercase();
                let is_string = key.ends_with('$');
                arrays.insert(
                    key,
                    ArraySlot {
                        base: *next_slot,
                        stride,
                        len: size * if is_string { 2 } else { 1 },
                        data_offset: None,
                    },
                );
                *next_slot += size * if is_string { 2 } else { 1 };
            }
        }
        _ => {}
    }
    Ok(())
}

fn arm64_cond_name(cond: u32) -> &'static str {
    match cond {
        0 => "eq",
        1 => "ne",
        0xA => "ge",
        0xB => "lt",
        0xC => "gt",
        0xD => "le",
        _ => "cond",
    }
}

fn arm32_cond_name(cond: u32) -> &'static str {
    match cond {
        0 => "eq",
        1 => "ne",
        0xA => "ge",
        0xB => "lt",
        0xC => "gt",
        0xD => "le",
        _ => "cond",
    }
}

#[derive(Clone, Copy, Default)]
struct NativeExits {
    for_label: Option<usize>,
    while_label: Option<usize>,
    repeat_label: Option<usize>,
}

fn compile_native_proc_call(
    c: &mut Compiler,
    name: &str,
    args: &[Expr],
    ret_args: &[Option<String>],
) -> Result<()> {
    let key = name.to_ascii_uppercase().replace('.', "_");
    let Some(label) = c.procedures.get(&key).copied() else {
        return Err(BasicError::new(format!(
            "ARM compiler: unsupported PROC {name}"
        )));
    };
    let has_ret = ret_args.iter().any(|v| v.is_some());
    if has_ret {
        let mut call_args = args.to_vec();
        for (index, ret) in ret_args.iter().enumerate() {
            if let Some(caller) = ret {
                // The parser inserts a numeric zero placeholder for RETURN-only
                // outputs. BASIC passes the current output-target value as the
                // incoming value, then appends a caller-slot output pointer.
                if matches!(call_args[index], Expr::Number(n) if n == 0.0) {
                    call_args[index] = Expr::Var(caller.clone());
                }
            }
        }
        let allocated_inputs = c.emit_call_args(&call_args)?;
        let mut extra = 0u32;
        for a in &call_args {
            extra += if c.is_string_expr(a) { 2 } else { 1 };
        }
        for ret in ret_args.iter() {
            if ret.is_some() {
                let caller = ret.as_ref().unwrap();
                // RETURN target can be string or numeric
                if caller.ends_with('$') {
                    if let Some(slot) = c.str_slots.get(&caller.to_ascii_uppercase()).copied() {
                        c.emit_slot_addr(extra, slot)?;
                    } else if let Some(offset) = c
                        .global_str_slots
                        .get(&caller.to_ascii_uppercase())
                        .copied()
                    {
                        c.emit_adr(extra, offset);
                    } else {
                        return Err(BasicError::new("ARM compiler: RETURN target var"));
                    }
                } else if let Some(slot) = c.slots.get(&caller.to_ascii_uppercase()).copied() {
                    c.emit_slot_addr(extra, slot)?;
                } else if let Some(offset) = c
                    .global_num_slots
                    .get(&caller.to_ascii_uppercase())
                    .copied()
                {
                    c.emit_adr(extra, offset);
                } else {
                    return Err(BasicError::new("ARM compiler: RETURN target var"));
                }
                extra += 1;
            }
        }
        c.emit_call(label);
        c.emit_reclaim_call_args(allocated_inputs)?;
    } else {
        let allocated_inputs = c.emit_call_args(args)?;
        c.emit_call(label);
        c.emit_reclaim_call_args(allocated_inputs)?;
    }
    Ok(())
}

fn compile_native_range(
    c: &mut Compiler,
    program: &Program,
    start: usize,
    end: usize,
) -> Result<()> {
    compile_native_range_with_exits(c, program, start, end, NativeExits::default())
}

fn compile_native_range_with_exits(
    c: &mut Compiler,
    program: &Program,
    start: usize,
    end: usize,
    exits: NativeExits,
) -> Result<()> {
    // Pre-create a code label for every line in this range so backward and
    // forward GOTO/GOSUB targets are placed when the walk reaches them.
    for line in &program.lines[start..end.min(program.lines.len())] {
        let number = line.number;
        if !c.line_labels.contains_key(&number) {
            let label = c.new_label();
            c.line_labels.insert(number, label);
        }
    }
    let mut index = start;
    while index < end && index < program.lines.len() {
        let line = &program.lines[index];
        c.current_line = line.number;
        if let Some(label) = c.line_labels.get(&line.number).copied() {
            c.place_label(label);
        }
        let mut skip_to = None;
        for stmt in line.statements.iter() {
            match stmt {
                Stmt::For {
                    var,
                    start,
                    end,
                    step,
                } => {
                    let next = find_native_end(program, index, NativeBlock::Next)?;
                    let done =
                        compile_native_for(c, program, index, next, var, start, end, step, exits)?;
                    let _ = done;
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::While(cond) => {
                    let next = find_native_end(program, index, NativeBlock::EndWhile)?;
                    let check = c.new_label();
                    let done = c.new_label();
                    c.place_label(check);
                    c.branch_if(cond, done, false)?;
                    let mut inner = exits;
                    inner.while_label = Some(done);
                    compile_native_range_with_exits(c, program, index + 1, next, inner)?;
                    c.emit_branch(check);
                    c.place_label(done);
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::Repeat => {
                    let next = find_native_end(program, index, NativeBlock::Until)?;
                    let check = c.new_label();
                    let done = c.new_label();
                    c.place_label(check);
                    let mut inner = exits;
                    inner.repeat_label = Some(done);
                    compile_native_range_with_exits(c, program, index + 1, next, inner)?;
                    if let Some(Stmt::Until(cond)) = program.lines[next].statements.first() {
                        c.branch_if(cond, check, false)?;
                    } else {
                        return Err(BasicError::new("ARM compiler: bad UNTIL"));
                    }
                    c.place_label(done);
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::IfBlock { cond } => {
                    let (else_index, end_index) = find_native_if(program, index)?;
                    let else_label = c.new_label();
                    let end_label = c.new_label();
                    c.branch_if(cond, else_label, false)?;
                    compile_native_range_with_exits(
                        c,
                        program,
                        index + 1,
                        else_index.unwrap_or(end_index),
                        exits,
                    )?;
                    if else_index.is_some() {
                        c.emit_branch(end_label);
                    }
                    c.place_label(else_label);
                    if let Some(else_index) = else_index {
                        compile_native_else_part(
                            c, program, else_index, end_index, exits, end_label,
                        )?;
                    }
                    c.place_label(end_label);
                    skip_to = Some(end_index + 1);
                    break;
                }
                Stmt::Case(expr) => {
                    let (clauses, end_index) = find_native_case(program, index)?;
                    let end_label = c.new_label();
                    let saved_cursor = c.temp_cursor;
                    let selector_slot = c.temp_base + saved_cursor;
                    let is_str = c.is_string_expr(expr);
                    let str_len_slot = if is_str {
                        c.temp_cursor += 2;
                        Some(selector_slot + 1)
                    } else {
                        c.temp_cursor += 1;
                        None
                    };
                    if is_str {
                        c.emit_string_value_to(expr, 1, 2)?;
                        c.emit_store(1, selector_slot)?;
                        c.emit_store(2, str_len_slot.unwrap())?;
                    } else {
                        c.emit_expr(expr, 0)?;
                        c.emit_store(0, selector_slot)?;
                    }
                    for (position, clause_index) in clauses.iter().enumerate() {
                        let next_clause = clauses.get(position + 1).copied().unwrap_or(end_index);
                        match program.lines[*clause_index].statements.first() {
                            Some(Stmt::When { tests, .. }) => {
                                let match_label = c.new_label();
                                let next_label = c.new_label();
                                for test in tests {
                                    emit_native_case_test(
                                        c,
                                        test,
                                        selector_slot,
                                        str_len_slot,
                                        match_label,
                                        is_str,
                                    )?;
                                }
                                c.emit_branch(next_label);
                                c.place_label(match_label);
                                compile_native_case_clause_body(
                                    c,
                                    program,
                                    *clause_index,
                                    next_clause,
                                    exits,
                                )?;
                                c.emit_branch(end_label);
                                c.place_label(next_label);
                            }
                            Some(Stmt::Otherwise { .. }) => {
                                compile_native_case_clause_body(
                                    c,
                                    program,
                                    *clause_index,
                                    next_clause,
                                    exits,
                                )?;
                                c.emit_branch(end_label);
                            }
                            _ => {}
                        }
                    }
                    c.place_label(end_label);
                    c.temp_cursor = saved_cursor;
                    skip_to = Some(end_index + 1);
                    break;
                }
                Stmt::Def { .. } => {
                    let end = find_native_def_end(program, index);
                    skip_to = Some(end + 1);
                    break;
                }
                Stmt::Exit(kind) => {
                    let upper = kind.to_ascii_uppercase();
                    let label = match upper.as_str() {
                        "FOR" => exits.for_label,
                        "WHILE" => exits.while_label,
                        "REPEAT" => exits.repeat_label,
                        "PROC" | "FN" => {
                            // Default return (numeric 0 / empty string ptr+len) for early EXIT.
                            c.emit_imm(0, 0)?;
                            c.emit_adr(1, 0);
                            c.emit_imm(2, 0)?;
                            c.return_label
                        }
                        _ => None,
                    }
                    .ok_or_else(|| {
                        BasicError::new(format!("ARM compiler: EXIT {upper} outside context"))
                    })?;
                    c.emit_branch(label);
                }
                Stmt::ReturnValue(expr) => {
                    if c.is_string_expr(expr) {
                        c.emit_string_value_to(expr, 1, 2)?;
                    } else {
                        c.emit_expr(expr, 0)?;
                    }
                    if let Some(label) = c.return_label {
                        c.emit_branch(label);
                    } else {
                        return Err(BasicError::new("ARM compiler: return outside function"));
                    }
                }
                Stmt::ProcCall {
                    name,
                    args,
                    ret_args,
                } => compile_native_proc_call(c, name, args, ret_args)?,
                Stmt::Return => {
                    if let Some(label) = c.return_label {
                        c.emit_branch(label);
                    } else {
                        c.emit_gosub_return()?;
                    }
                }
                Stmt::End | Stmt::Stop => {
                    if let Some(label) = c.return_label {
                        c.emit_branch_default_return(label)?;
                    } else if let Some(label) = c.done_label {
                        c.emit_branch(label);
                    }
                }
                Stmt::Dim(_) => {}
                Stmt::Print { items, newline } => c.emit_print(items, *newline)?,
                Stmt::Nop
                | Stmt::Next(_)
                | Stmt::EndWhile
                | Stmt::Until(_)
                | Stmt::Else
                | Stmt::ElseWithIf(_)
                | Stmt::EndIf => {}
                other => compile_native_stmt(c, other)?,
            }
        }
        index = skip_to.unwrap_or(index + 1);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compile_native_for(
    c: &mut Compiler,
    program: &Program,
    line_index: usize,
    next_index: usize,
    var: &str,
    start: &Expr,
    end: &Expr,
    step: &Option<Expr>,
    exits: NativeExits,
) -> Result<usize> {
    let step_value = match step {
        Some(Expr::Number(n)) => *n,
        Some(_) => return Err(BasicError::new("ARM compiler: FOR STEP must be constant")),
        None => 1.0,
    };
    c.emit_expr(start, 0)?;
    c.emit_store_var_num(0, var)?;
    let check = c.new_label();
    let done = c.new_label();
    c.place_label(check);
    let op = if step_value >= 0.0 {
        BinOp::Gt
    } else {
        BinOp::Lt
    };
    c.emit_compare_branch(op, &Expr::Var(var.to_string()), end, done, true)?;
    let mut inner = exits;
    inner.for_label = Some(done);
    compile_native_range_with_exits(c, program, line_index + 1, next_index, inner)?;
    let increment = Expr::Binary(
        BinOp::Add,
        Box::new(Expr::Var(var.to_string())),
        Box::new(Expr::Number(step_value)),
    );
    c.emit_expr(&increment, 0)?;
    c.emit_store_var_num(0, var)?;
    c.emit_branch(check);
    c.place_label(done);
    Ok(done)
}

#[derive(Clone, Copy)]
enum NativeBlock {
    Next,
    EndWhile,
    Until,
}

fn find_native_end(program: &Program, start: usize, block: NativeBlock) -> Result<usize> {
    let mut depth = 0i32;
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in line.statements.iter() {
            let (opens, closes) = match block {
                NativeBlock::Next => (
                    matches!(stmt, Stmt::For { .. }),
                    matches!(stmt, Stmt::Next(_)),
                ),
                NativeBlock::EndWhile => (
                    matches!(stmt, Stmt::While(_)),
                    matches!(stmt, Stmt::EndWhile),
                ),
                NativeBlock::Until => {
                    (matches!(stmt, Stmt::Repeat), matches!(stmt, Stmt::Until(_)))
                }
            };
            if opens {
                depth += 1;
            }
            if closes {
                depth -= 1;
                if depth == 0 {
                    return Ok(index);
                }
            }
        }
    }
    Err(BasicError::new("ARM compiler: unmatched block"))
}

/// Finds the first ELSE/ELSE IF of the IF chain whose opener is at
/// `start` (an IF block line, or an ELSE IF line opening a chain
/// link at depth 1 sharing the outer ENDIF), plus the ENDIF line.
fn find_native_if(program: &Program, start: usize) -> Result<(Option<usize>, usize)> {
    let mut depth = 0i32;
    let mut else_index = None;
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in line.statements.iter() {
            match stmt {
                Stmt::IfBlock { .. } => depth += 1,
                Stmt::ElseWithIf(_) if index == start => depth = 1,
                Stmt::Else if depth == 1 && index != start => {
                    if else_index.is_none() {
                        else_index = Some(index);
                    }
                }
                Stmt::ElseWithIf(_) if depth == 1 && index != start => {
                    if else_index.is_none() {
                        else_index = Some(index);
                    }
                }
                Stmt::EndIf => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok((else_index, index));
                    }
                }
                _ => {}
            }
        }
    }
    Err(BasicError::new("ARM compiler: unmatched IF"))
}

/// Compiles the else part of an IF chain starting at `else_index`
/// (an ELSE or ELSE IF line), branching to `end_label` when the
/// chosen branch completes. Chain links recurse.
fn compile_native_else_part(
    c: &mut Compiler,
    program: &Program,
    else_index: usize,
    end_index: usize,
    exits: NativeExits,
    end_label: usize,
) -> Result<()> {
    let else_stmt = program.lines[else_index]
        .statements
        .iter()
        .find(|stmt| matches!(stmt, Stmt::Else | Stmt::ElseWithIf(_)))
        .cloned();
    match else_stmt {
        Some(Stmt::ElseWithIf(inner)) => match &*inner {
            Stmt::IfBlock { cond } => {
                let (next_else, shared_end) = find_native_if(program, else_index)?;
                // False condition goes to the NEXT chain link (or
                // falls through past the then-body to the end).
                let false_label = c.new_label();
                c.branch_if(cond, false_label, false)?;
                compile_native_range_with_exits(
                    c,
                    program,
                    else_index + 1,
                    next_else.unwrap_or(shared_end),
                    exits,
                )?;
                if let Some(next_else) = next_else {
                    c.emit_branch(end_label);
                    c.place_label(false_label);
                    compile_native_else_part(c, program, next_else, shared_end, exits, end_label)?;
                } else {
                    c.place_label(false_label);
                }
                Ok(())
            }
            _ => {
                // Inline ELSE IF: its statements are self-contained;
                // anything after it up to ENDIF is unreachable.
                compile_native_stmt(c, &inner)?;
                c.emit_branch(end_label);
                Ok(())
            }
        },
        _ => compile_native_range_with_exits(c, program, else_index + 1, end_index, exits),
    }
}

fn find_native_case(program: &Program, start: usize) -> Result<(Vec<usize>, usize)> {
    let mut depth = 0i32;
    let mut clauses = Vec::new();
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in line.statements.iter() {
            match stmt {
                Stmt::Case(_) => depth += 1,
                Stmt::When { .. } | Stmt::Otherwise { .. } if depth == 1 => clauses.push(index),
                Stmt::EndCase => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok((clauses, index));
                    }
                }
                _ => {}
            }
        }
    }
    Err(BasicError::new("ARM compiler: unmatched CASE"))
}

fn compile_native_case_clause_body(
    c: &mut Compiler,
    program: &Program,
    clause_index: usize,
    next_clause: usize,
    exits: NativeExits,
) -> Result<()> {
    c.current_line = program.lines[clause_index].number;
    // Inline body on the WHEN/OTHERWISE line.
    let inline: Vec<Stmt> = match program.lines[clause_index].statements.first() {
        Some(Stmt::When { body, .. }) | Some(Stmt::Otherwise { body }) => body.clone(),
        _ => Vec::new(),
    };
    for stmt in &inline {
        match stmt {
            Stmt::Exit(kind) => {
                let upper = kind.to_ascii_uppercase();
                let label = match upper.as_str() {
                    "FOR" => exits.for_label,
                    "WHILE" => exits.while_label,
                    "REPEAT" => exits.repeat_label,
                    "PROC" | "FN" => {
                        // Default return (numeric 0 / empty string ptr+len) for early EXIT.
                        c.emit_imm(0, 0)?;
                        c.emit_adr(1, 0);
                        c.emit_imm(2, 0)?;
                        c.return_label
                    }
                    _ => None,
                }
                .ok_or_else(|| {
                    BasicError::new(format!("ARM compiler: EXIT {upper} outside context"))
                })?;
                c.emit_branch(label);
            }
            Stmt::ReturnValue(expr) => {
                if c.is_string_expr(expr) {
                    c.emit_string_value_to(expr, 1, 2)?;
                } else {
                    c.emit_expr(expr, 0)?;
                }
                if let Some(label) = c.return_label {
                    c.emit_branch(label);
                } else {
                    c.emit_gosub_return()?;
                }
            }
            Stmt::Return => {
                if let Some(label) = c.return_label {
                    c.emit_branch(label);
                } else {
                    c.emit_gosub_return()?;
                }
            }
            Stmt::ProcCall {
                name,
                args,
                ret_args,
            } => compile_native_proc_call(c, name, args, ret_args)?,
            _ => compile_native_stmt(c, stmt)?,
        }
    }
    compile_native_range_with_exits(c, program, clause_index + 1, next_clause, exits)
}

fn emit_native_case_test(
    c: &mut Compiler,
    test: &CaseTest,
    selector_slot: usize,
    selector_len_slot: Option<usize>,
    match_label: usize,
    is_str: bool,
) -> Result<()> {
    match test {
        CaseTest::Value(expr) => {
            if is_str {
                c.emit_string_case_eq(
                    expr,
                    selector_slot,
                    selector_len_slot.unwrap(),
                    match_label,
                )?;
            } else {
                c.emit_expr(expr, 0)?;
                c.emit_load(1, selector_slot)?;
                c.emit_cmp_reg(0, 1);
                c.emit_bcond_label(0, match_label); // eq
            }
        }
        CaseTest::Range(start, end) => {
            if is_str {
                let len_slot = selector_len_slot.unwrap();
                let ok1 = c.new_label();
                c.emit_string_case_order(BinOp::Ge, start, selector_slot, len_slot, ok1)?;
                let fail = c.new_label();
                c.emit_branch(fail);
                c.place_label(ok1);
                c.emit_string_case_order(BinOp::Le, end, selector_slot, len_slot, match_label)?;
                c.place_label(fail);
                return Ok(());
            }
            let ok1 = c.new_label();
            c.emit_load(0, selector_slot)?;
            c.emit_expr(start, 1)?;
            c.emit_cmp_reg(0, 1); // selector < start?
            c.emit_bcond_label(0xA, ok1); // ge => ok
            let fail = c.new_label();
            c.emit_branch(fail);
            c.place_label(ok1);
            c.emit_expr(end, 1)?;
            c.emit_load(0, selector_slot)?;
            c.emit_cmp_reg(0, 1); // selector <= end? (selector - end <= 0)
            c.emit_bcond_label(0xD, match_label); // le
            c.place_label(fail);
        }
        CaseTest::Compare(op, expr) => {
            if is_str {
                let len_slot = selector_len_slot.unwrap();
                match op {
                    BinOp::Eq => {
                        c.emit_string_case_eq(expr, selector_slot, len_slot, match_label)?;
                    }
                    BinOp::Ne => {
                        // Equality helper falls through on not-equal, branches to a
                        // local label on equal; invert by branching to match in between.
                        let eq_label = c.new_label();
                        c.emit_string_case_eq(expr, selector_slot, len_slot, eq_label)?;
                        c.emit_branch(match_label);
                        c.place_label(eq_label);
                    }
                    _ => {
                        c.emit_string_case_order(*op, expr, selector_slot, len_slot, match_label)?;
                    }
                }
                return Ok(());
            }
            c.emit_load(0, selector_slot)?;
            c.emit_expr(expr, 1)?;
            c.emit_cmp_reg(0, 1);
            let cond = match op {
                BinOp::Eq => 0u32,
                BinOp::Ne => 1,
                BinOp::Lt => 0xB,
                BinOp::Le => 0xD,
                BinOp::Gt => 0xC,
                BinOp::Ge => 0xA,
                _ => return Err(BasicError::new("ARM compiler: bad CASE compare")),
            };
            c.emit_bcond_label(cond, match_label);
        }
    }
    Ok(())
}

fn compile_native_function(
    c: &mut Compiler,
    program: &Program,
    label: usize,
    start: usize,
    end: usize,
    params: &[String],
    ret_params: &[String],
) -> Result<()> {
    let saved_slots = std::mem::take(&mut c.slots);
    let saved_str_slots = std::mem::take(&mut c.str_slots);
    let saved_private_slots = std::mem::take(&mut c.private_slots);
    let saved_private_str_slots = std::mem::take(&mut c.private_str_slots);
    let saved_return = c.return_label;
    let saved_line_labels = std::mem::take(&mut c.line_labels);
    let saved_done_label = c.done_label.take();
    let saved_error_handler = c.error_handler.take();
    let saved_arrays = std::mem::take(&mut c.arrays);
    let mut slots = HashMap::new();
    let mut arrays = HashMap::new();
    let mut str_slots = HashMap::new();
    let mut next_slot = 0usize;
    for param in params {
        let key = param.to_ascii_uppercase();
        if key.ends_with('$') {
            str_slots.insert(key, next_slot);
            next_slot += 2;
        } else {
            slots.insert(key, next_slot);
            next_slot += 1;
        }
    }
    let mut last = None;
    for line in program
        .lines
        .iter()
        .take(end.min(program.lines.len()))
        .skip(start + 1)
    {
        for stmt in line.statements.iter() {
            collect_native_slots(
                stmt,
                &mut slots,
                &mut arrays,
                &mut next_slot,
                &mut last,
                &mut str_slots,
            )?;
        }
    }
    c.temp_base = next_slot;
    c.temp_cursor = 0;
    c.arrays = arrays;
    // Shared top-level (.data) arrays remain visible unless this unit DIMs
    // a frame array of the same name.
    for (key, array) in &saved_arrays {
        if array.data_offset.is_some() {
            c.arrays.entry(key.clone()).or_insert(*array);
        }
    }
    c.next_slot = next_slot;
    c.slots = slots;
    c.str_slots = str_slots;
    let frame = match c.mode {
        ArmMode::Arm64 => (c.next_slot as u32 + 16) * 8,
        ArmMode::Arm32 => (c.next_slot as u32 + 16) * 4,
    };
    c.place_label(label);
    match c.mode {
        ArmMode::Arm64 => {
            c.emit_word(0xA9BF_7BFD, "stp x29, x30, [sp, #-16]!");
            c.emit_word(0x9100_03FD, "mov x29, sp");
            c.emit_word(
                0xD100_03FF | ((frame & 0xFFF) << 10),
                format!("sub sp, sp, #{}", frame),
            );
        }
        ArmMode::Arm32 => {
            c.emit_word(0xE92D_4800, "push {r11, lr}");
            c.emit_word(0xE1A0_B00D, "mov r11, sp");
            c.emit_word(
                0xE24D_D000 | (frame & 0xFFF),
                format!("sub sp, sp, #{}", frame),
            );
        }
    }
    let mut reg = 0u32;
    for param in params {
        let key = param.to_ascii_uppercase();
        if key.ends_with('$') {
            let slot = *c.str_slots.get(&key).unwrap();
            c.emit_store(reg, slot)?; // ptr
            c.emit_store(reg + 1, slot + 1)?; // len
            reg += 2;
        } else {
            let slot = *c.slots.get(&key).unwrap();
            c.emit_store(reg, slot)?;
            reg += 1;
        }
    }
    // For RETURN params: caller passes addresses in regs after normal args.
    // Save those addresses into temp slots so we can write back on return.
    let mut ret_ptr_slots: Vec<(usize, usize, bool)> = Vec::new(); // (param_slot, ptr_temp_slot, is_string)
    let mut extra_reg = reg;
    for param in params {
        let key = param.to_ascii_uppercase();
        if ret_params.iter().any(|p| p.eq_ignore_ascii_case(&key)) {
            let ptr_slot = c.temp_base + c.temp_cursor;
            c.temp_cursor += 1;
            c.emit_store(extra_reg, ptr_slot)?;
            let is_str = key.ends_with('$');
            let param_slot = if is_str {
                *c.str_slots.get(&key).unwrap()
            } else {
                *c.slots.get(&key).unwrap()
            };
            ret_ptr_slots.push((param_slot, ptr_slot, is_str));
            extra_reg += 1;
        }
    }
    // PRIVATE numeric scalars: persistent per-PROC/FN storage in emitted .data.
    let slot_size = if c.mode == ArmMode::Arm64 { 8 } else { 4 };
    let mut private_names = Vec::new();
    for private_line in program
        .lines
        .iter()
        .take(end.min(program.lines.len()))
        .skip(start + 1)
    {
        for nested in private_line.statements.iter() {
            if let Stmt::Private(names) = nested {
                private_names.extend(names.clone());
            }
        }
    }
    for name in private_names {
        let key = name.to_ascii_uppercase();
        // Remove any shadowing frame slot reserved while scanning; private storage
        // replaces it. BASIC PRIVATE is localized to this definition.
        let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
        c.data.extend_from_slice(&vec![0; pad]);
        let offset = c.data.len();
        if key.ends_with('$') {
            c.str_slots.remove(&key);
            if !c.private_str_slots.contains_key(&key) {
                c.data.extend_from_slice(&vec![0; slot_size * 2]); // ptr + len
                c.private_str_slots.insert(key, offset);
            }
        } else {
            c.slots.remove(&key);
            if !c.private_slots.contains_key(&key) {
                c.data.extend_from_slice(&vec![0; slot_size]);
                c.private_slots.insert(key, offset);
            }
        }
    }

    // Shared globals are shadowed in this unit only by parameters and LOCALs
    // (PRIVATE replacements were removed above). Drop frame slots for other
    // global names so variable resolution falls through to the .data cells.
    {
        let mut local_names: Vec<String> = Vec::new();
        for local_line in program
            .lines
            .iter()
            .take(end.min(program.lines.len()))
            .skip(start + 1)
        {
            for nested in local_line.statements.iter() {
                if let Stmt::Local(names) = nested {
                    local_names.extend(names.clone());
                }
            }
        }
        let shadowed = |key: &str| {
            params.iter().any(|p| p.eq_ignore_ascii_case(key))
                || local_names.iter().any(|n| n.eq_ignore_ascii_case(key))
        };
        let num_keys: Vec<String> = c.global_num_slots.keys().cloned().collect();
        for key in num_keys {
            if !shadowed(&key) {
                c.slots.remove(&key);
            }
        }
        let str_keys: Vec<String> = c.global_str_slots.keys().cloned().collect();
        for key in str_keys {
            if !shadowed(&key) {
                c.str_slots.remove(&key);
            }
        }
        // LOCAL variables start at their type default (hosted localize_names
        // semantics) unless shadowed by a parameter of the same name.
        let mut seen_locals: Vec<String> = Vec::new();
        for name in &local_names {
            let key = name.to_ascii_uppercase();
            if seen_locals.contains(&key) || params.iter().any(|p| p.eq_ignore_ascii_case(&key)) {
                continue;
            }
            seen_locals.push(key.clone());
            if key.ends_with('$') {
                if let Some(slot) = c.str_slots.get(&key).copied() {
                    c.emit_adr(1, 0);
                    c.emit_imm(2, 0)?;
                    c.emit_store_pair_slot(1, 2, slot)?;
                }
            } else if let Some(slot) = c.slots.get(&key).copied() {
                c.emit_imm(0, 0)?;
                c.emit_store(0, slot)?;
            }
        }
    }

    let return_label = c.new_label();
    c.return_label = Some(return_label);
    let inline_expr = program.lines.get(start).and_then(|line| {
        line.statements.iter().find_map(|stmt| match stmt {
            Stmt::Def { inline, .. } => inline.clone(),
            _ => None,
        })
    });
    if let Some(expr) = inline_expr {
        if c.is_string_expr(&expr) {
            c.emit_string_value_to(&expr, 1, 2)?;
        } else {
            c.emit_expr(&expr, 0)?;
        }
        if let Some(label) = c.return_label {
            c.emit_branch(label);
        } else {
            return Err(BasicError::new("ARM compiler: return outside function"));
        }
    } else {
        compile_native_range(c, program, start + 1, end)?;
    }
    // Default return: numeric 0 / empty string (ptr=data[0], len=0).
    c.emit_imm(0, 0)?;
    c.emit_adr(1, 0);
    c.emit_imm(2, 0)?;
    c.place_label(return_label);
    // write back RETURN params
    for (param_slot, ptr_slot, is_str) in ret_ptr_slots {
        c.emit_load(1, ptr_slot)?; // destination caller slot address
        if is_str {
            c.emit_load(0, param_slot)?; // ptr
            c.emit_store_base(0, 1)?;
            c.emit_load(0, param_slot + 1)?; // len
            let off = if c.mode == ArmMode::Arm64 { 8 } else { 4 };
            c.emit_add_imm(1, 1, off)?;
            c.emit_store_base(0, 1)?;
        } else {
            c.emit_load(0, param_slot)?;
            c.emit_store_base(0, 1)?;
        }
    }
    match c.mode {
        ArmMode::Arm64 => {
            c.emit_word(
                0x9100_03FF | ((frame & 0xFFF) << 10),
                format!("add sp, sp, #{}", frame),
            );
            c.emit_word(0xA8C1_7BFD, "ldp x29, x30, [sp], #16");
            c.emit_word(0xD65F_03C0, "ret");
        }
        ArmMode::Arm32 => {
            c.emit_word(
                0xE28D_D000 | (frame & 0xFFF),
                format!("add sp, sp, #{}", frame),
            );
            c.emit_word(0xE8BD_8800, "pop {r11, pc}");
        }
    }
    c.return_label = saved_return;
    c.line_labels = saved_line_labels;
    c.done_label = saved_done_label;
    c.error_handler = saved_error_handler;
    c.arrays = saved_arrays;
    c.slots = saved_slots;
    c.str_slots = saved_str_slots;
    c.private_slots = saved_private_slots;
    c.private_str_slots = saved_private_str_slots;
    Ok(())
}

fn native_dim_const(expr: &Expr) -> Result<i64> {
    match expr {
        Expr::Number(n) if n.fract() == 0.0 => Ok(*n as i64),
        Expr::Unary(UnOp::Neg, inner) => Ok(-native_dim_const(inner)?),
        Expr::Binary(op, left, right) => {
            let a = native_dim_const(left)?;
            let b = native_dim_const(right)?;
            match op {
                BinOp::Add => Ok(a + b),
                BinOp::Sub => Ok(a - b),
                BinOp::Mul => Ok(a * b),
                BinOp::Mod if b != 0 => Ok(a % b),
                BinOp::IDiv if b != 0 => Ok(a / b),
                _ => Err(BasicError::new("ARM compiler: DIM must be constant")),
            }
        }
        _ => Err(BasicError::new("ARM compiler: DIM must be constant")),
    }
}

fn collect_native_return_values(stmts: &[Stmt], out: &mut Vec<Expr>) {
    for stmt in stmts {
        match stmt {
            Stmt::ReturnValue(expr) => out.push(expr.clone()),
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_native_return_values(then_body, out);
                collect_native_return_values(else_body, out);
            }
            _ => {}
        }
    }
}

fn find_native_def_end(program: &Program, start: usize) -> usize {
    if start < program.lines.len()
        && program.lines[start].statements.iter().any(|stmt| {
            matches!(
                stmt,
                Stmt::Def {
                    inline: Some(_),
                    ..
                }
            )
        })
    {
        return start;
    }
    let mut depth = 0i32;
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in line.statements.iter() {
            match stmt {
                Stmt::Def { .. } => {
                    if index > start && depth == 0 {
                        return index;
                    }
                    depth += 1;
                }
                Stmt::EndDef => {
                    depth -= 1;
                    if depth == 0 {
                        return index;
                    }
                }
                _ => {}
            }
        }
    }
    program.lines.len()
}

fn contains_call(expr: &Expr) -> bool {
    match expr {
        Expr::Call(_, _) => true,
        Expr::Unary(_, inner) => contains_call(inner),
        Expr::Binary(_, left, right) => contains_call(left) || contains_call(right),
        _ => false,
    }
}
