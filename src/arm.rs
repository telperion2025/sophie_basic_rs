use std::collections::HashMap;

use crate::ast::{BinOp, Expr, PrintItem, PrintSep, Stmt, UnOp};
use crate::error::{BasicError, Result};
use crate::parser::{parse_program, Program};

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
        return_label: None,
        temp_base: 0,
        temp_cursor: 0,
        arrays: HashMap::new(),
        next_slot: 0,
        data: Vec::new(),
        data_fixups: Vec::new(),
        str_slots: HashMap::new(),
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
}

#[derive(Debug, Clone, Copy)]
struct ArraySlot {
    base: usize,
    stride: usize,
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
    return_label: Option<usize>,
    temp_base: usize,
    temp_cursor: usize,
    arrays: HashMap<String, ArraySlot>,
    next_slot: usize,
    data: Vec<u8>,
    data_fixups: Vec<(usize, usize, u32)>,
    str_slots: HashMap<String, usize>, // base slot: ptr at base, len at base+1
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
                self.emit_expr(inner, reg)?;
                match self.mode {
                    ArmMode::Arm64 => {
                        let word = 0xCB00_0000 | (reg << 16) | (0x1F << 5) | reg;
                        self.emit_word(word, format!("neg x{}, x{}", reg, reg));
                    }
                    ArmMode::Arm32 => {
                        let word = 0xE260_0000 | (reg << 12) | reg;
                        self.emit_word(word, format!("rsb r{}, r{}, #0", reg, reg));
                    }
                }
            }
            Expr::Unary(UnOp::Not, _) => {
                return Err(BasicError::new("ARM compiler: NOT is not native yet"));
            }
            Expr::Binary(op, left, right) => {
                if contains_call(left) || contains_call(right) {
                    if reg != 0 {
                        return Err(BasicError::new(
                            "ARM compiler: call expression requires result register 0",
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
                    self.emit_binop(*op, 0, 1)?;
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
                            let slot = *self
                                .str_slots
                                .get(&v.to_ascii_uppercase())
                                .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
                            self.emit_load(reg, slot + 1)?;
                            return Ok(());
                        }
                        _ => {
                            return Err(BasicError::new(
                                "ARM compiler: LEN supports string var/literal",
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
                            let slot = *self
                                .str_slots
                                .get(&v.to_ascii_uppercase())
                                .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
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
                            return Ok(());
                        }
                        _ => {
                            return Err(BasicError::new(
                                "ARM compiler: ASC supports string var/literal",
                            ))
                        }
                    }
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
                self.emit_call_args(args)?;
                self.emit_call(label);
                if reg != 0 {
                    self.emit_move(reg, 0)?;
                }
            }
            Expr::Var(name) => {
                let slot = *self.slots.get(&name.to_ascii_uppercase()).ok_or_else(|| {
                    BasicError::new(format!("ARM compiler: unknown variable {name}"))
                })?;
                self.emit_load(reg, slot)?;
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
                self.emit_word(0xE350_0000, format!("cmp r{}, #0", reg));
                let at = self.bytes.len();
                let base = if nonzero { 0x1A00_0000 } else { 0x0A00_0000 };
                self.emit_word(
                    base,
                    format!("{} L{}", if nonzero { "bne" } else { "beq" }, label),
                );
                self.fixups.push(Fixup {
                    at,
                    label,
                    kind: FixupKind::B,
                    reg: 0,
                });
            }
        }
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
            _ => {
                return Err(BasicError::new(
                    "ARM compiler: unsupported binary operation in call context",
                ))
            }
        }
        Ok(())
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
        let base_offset = (array.base * if self.mode == ArmMode::Arm64 { 8 } else { 4 }) as u32;
        self.emit_add_imm(2, 31, base_offset)?;
        self.emit_add_regs(2, 2, 0);
        self.emit_load_base(reg, 2)?;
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
        let base_offset = (array.base * if self.mode == ArmMode::Arm64 { 8 } else { 4 }) as u32;
        self.emit_add_imm(2, 31, base_offset)?;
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

    fn emit_call_args(&mut self, args: &[Expr]) -> Result<()> {
        if args.iter().any(contains_call) {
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
        Ok(())
    }

    fn emit_slot_addr(&mut self, dst: u32, slot: usize) -> Result<()> {
        let offset = (slot * if self.mode == ArmMode::Arm64 { 8 } else { 4 }) as u32;
        self.emit_add_imm(dst, 31, offset)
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
                self.emit_word(
                    0xE28F_0000 | (reg << 12),
                    format!("add r{}, pc, data+{}", reg, data_offset),
                );
            }
        }
        self.data_fixups.push((at, data_offset, reg));
    }

    fn emit_store_pair_slot(&mut self, ptr_reg: u32, len_reg: u32, slot: usize) -> Result<()> {
        self.emit_store(ptr_reg, slot)?;
        self.emit_store(len_reg, slot + 1)?;
        Ok(())
    }

    fn emit_load_pair_slot(&mut self, ptr_reg: u32, len_reg: u32, slot: usize) -> Result<()> {
        self.emit_load(ptr_reg, slot)?;
        self.emit_load(len_reg, slot + 1)?;
        Ok(())
    }

    fn write_string_var(&mut self, name: &str) -> Result<()> {
        let slot = *self
            .str_slots
            .get(&name.to_ascii_uppercase())
            .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_load(1, slot)?; // ptr
                self.emit_load(2, slot + 1)?; // len
                self.emit_imm(0, 1)?;
                self.emit_imm(8, 64)?;
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_load(1, slot)?;
                self.emit_load(2, slot + 1)?;
                self.emit_imm(0, 1)?;
                self.emit_imm(7, 4)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        Ok(())
    }

    fn patch_data(&mut self) -> Result<()> {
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
                    let d = target as isize - (at as isize + 8);
                    if !(0..=4095).contains(&d) {
                        return Err(BasicError::new("ARM compiler: string data out of range"));
                    }
                    let word = 0xE28F_0000
                        | ((self.bytes[at + 2] as u32 & 0xF) << 12)
                        | (d as u32 & 0xFFF);
                    self.write_word(at, word)?;
                }
            }
        }
        let data = std::mem::take(&mut self.data);
        self.bytes.extend(data);
        Ok(())
    }

    fn emit_print(&mut self, items: &[PrintItem], newline: bool) -> Result<()> {
        for item in items {
            if item.sep == PrintSep::Comma {
                return Err(BasicError::new(
                    "ARM compiler: comma PRINT is not native yet",
                ));
            }
            match &item.expr {
                Expr::Str(text) => self.write_string(text)?,
                Expr::Var(name) if name.ends_with('$') => self.write_string_var(name)?,
                Expr::Call(name, args) if name.eq_ignore_ascii_case("CHR$") && args.len() == 1 => {
                    self.emit_expr(&args[0], 0)?;
                    self.emit_print_chr()?;
                }
                expr => {
                    self.emit_expr(expr, 0)?;
                    self.emit_print_int()?;
                }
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
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(0, 1)?;
                self.emit_adr(1, offset);
                self.emit_imm(2, text.len() as i64)?;
                self.emit_imm(8, 64)?;
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_imm(0, 1)?;
                self.emit_adr(1, offset);
                self.emit_imm(2, text.len() as i64)?;
                self.emit_imm(7, 4)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        Ok(())
    }

    fn emit_print_int(&mut self) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_print_int_arm64(),
            ArmMode::Arm32 => self.emit_print_int_arm32(),
        }
    }

    fn emit_print_int_arm64(&mut self) -> Result<()> {
        // input: x0 = value. clobbers x1-x6,x8.
        // Build decimal string at [sp .. sp+40), write via syscall.
        let is_neg = self.new_label();
        let digits = self.new_label();
        let loop_div = self.new_label();
        let done = self.new_label();
        let write_it = self.new_label();
        let not_zero = self.new_label();
        let has_digits = self.new_label();
        let no_minus = self.new_label();
        // x6=end ptr, x5=cur ptr
        self.emit_add_imm(6, 31, 40)?; // x6 = sp + 40
        self.emit_word(0xAA06_03E5, "mov x5, x6"); // mov x5, x6
        self.emit_imm(4, 0)?; // x4 = sign
        self.emit_word(0xF100_001F, "cmp x0, #0");
        self.emit_bcond_label(0xB, is_neg); // lt
        self.emit_branch(digits);
        self.place_label(is_neg);
        self.emit_imm(4, 1)?;
        self.emit_word(0xCB00_03E0, "neg x0, x0");
        self.emit_branch(digits);
        self.place_label(digits);
        // if x0 == 0
        self.emit_word(0xF100_001F, "cmp x0, #0");
        self.emit_bcond_label(1, not_zero); // ne
                                            // if no digits yet emit '0'
        self.emit_word(0xEB06_00BF, "cmp x5, x6");
        self.emit_bcond_label(1, has_digits); // ne => has digits
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(2, b'0' as i64)?;
        self.emit_word(0x3900_00A2, "strb w2, [x5]");
        self.emit_branch(has_digits);
        self.place_label(not_zero);
        self.place_label(loop_div);
        self.emit_word(0xF100_001F, "cmp x0, #0");
        self.emit_bcond_label(0, done); // eq
        self.emit_imm(3, 10)?;
        self.emit_word(0x9AC3_0C01, "udiv x1, x0, x3"); // x1 = x0/10
        self.emit_word(0x9B03_0822, "msub x2, x1, x3, x0"); // rem
        self.emit_add_imm(2, 2, b'0' as u32)?;
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_word(0x3900_00A2, "strb w2, [x5]");
        self.emit_word(0xAA01_03E0, "mov x0, x1");
        self.emit_branch(loop_div);
        self.place_label(done);
        self.place_label(has_digits);
        // minus?
        self.emit_word(0xF100_009F, "cmp x4, #0");
        self.emit_bcond_label(0, no_minus); // eq
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(2, b'-' as i64)?;
        self.emit_word(0x3900_00A2, "strb w2, [x5]");
        self.place_label(no_minus);
        self.place_label(write_it);
        // write(1, x5, x6-x5)
        self.emit_word(0xCB05_00C2, "sub x2, x6, x5");
        self.emit_word(0xAA05_03E1, "mov x1, x5");
        self.emit_imm(0, 1)?;
        self.emit_imm(8, 64)?;
        self.emit_word(0xD400_0001, "svc #0");
        Ok(())
    }

    fn emit_print_int_arm32(&mut self) -> Result<()> {
        // input r0=value. clobbers r1-r7.
        let is_neg = self.new_label();
        let digits = self.new_label();
        let loop_div = self.new_label();
        let done = self.new_label();
        let not_zero = self.new_label();
        let has_digits = self.new_label();
        let no_minus = self.new_label();
        let write_it = self.new_label();
        // r6=end ptr = sp+40, r5=cur
        self.emit_add_imm(6, 13, 40)?; // add r6, sp, #40
        self.emit_word(0xE1A0_5006, "mov r5, r6");
        self.emit_imm(4, 0)?; // sign flag
        self.emit_word(0xE350_0000, "cmp r0, #0");
        self.emit_bcond_label(0xB, is_neg); // lt
        self.emit_branch(digits);
        self.place_label(is_neg);
        self.emit_imm(4, 1)?;
        self.emit_word(0xE260_0000, "rsb r0, r0, #0"); // neg
        self.emit_branch(digits);
        self.place_label(digits);
        self.emit_word(0xE350_0000, "cmp r0, #0");
        self.emit_bcond_label(1, not_zero); // ne
        self.emit_word(0xE155_0006, "cmp r5, r6");
        self.emit_bcond_label(1, has_digits); // ne
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(2, b'0' as i64)?;
        self.emit_word(0xE5C5_2000, "strb r2, [r5]"); // strb r2,[r5]
        self.emit_branch(has_digits);
        self.place_label(not_zero);
        self.place_label(loop_div);
        self.emit_word(0xE350_0000, "cmp r0, #0");
        self.emit_bcond_label(0, done); // eq
        self.emit_imm(3, 10)?;
        // r1 = r0 / 10 (unsigned ok for positive)
        self.emit_word(0xE730_F310, "udiv r1, r0, r3");
        // r2 = r0 - r1*r3 (remainder)
        self.emit_word(0xE060_2391, "mls r2, r1, r3, r0");
        self.emit_add_imm(2, 2, b'0' as u32)?;
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_word(0xE5C5_2000, "strb r2, [r5]");
        self.emit_word(0xE1A0_0001, "mov r0, r1");
        self.emit_branch(loop_div);
        self.place_label(done);
        self.place_label(has_digits);
        self.emit_word(0xE354_0000, "cmp r4, #0");
        self.emit_bcond_label(0, no_minus); // eq
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(2, b'-' as i64)?;
        self.emit_word(0xE5C5_2000, "strb r2, [r5]");
        self.place_label(no_minus);
        self.place_label(write_it);
        // r2 = r6-r5, r1=r5, r0=1, r7=4, svc
        self.emit_word(0xE046_2005, "sub r2, r6, r5");
        self.emit_word(0xE1A0_1005, "mov r1, r5");
        self.emit_imm(0, 1)?;
        self.emit_imm(7, 4)?;
        self.emit_word(0xEF00_0000, "svc #0");
        Ok(())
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

    fn emit_print_chr(&mut self) -> Result<()> {
        // input: r0/x0 = char code. write 1 byte from stack.
        match self.mode {
            ArmMode::Arm64 => {
                // store byte at [sp]
                self.emit_word(0x3900_03E0, "strb w0, [sp]");
                self.emit_imm(0, 1)?; // fd
                self.emit_word(0x9100_03E1, "mov x1, sp"); // buf
                self.emit_imm(2, 1)?; // len
                self.emit_imm(8, 64)?; // write
                self.emit_word(0xD400_0001, "svc #0");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE5CD_0000, "strb r0, [sp]");
                self.emit_imm(0, 1)?;
                self.emit_word(0xE1A0_100D, "mov r1, sp");
                self.emit_imm(2, 1)?;
                self.emit_imm(7, 4)?;
                self.emit_word(0xEF00_0000, "svc #0");
            }
        }
        Ok(())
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

    fn is_string_expr(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Str(_)) || matches!(expr, Expr::Var(n) if n.ends_with('$'))
    }

    fn emit_string_value(&mut self, expr: &Expr) -> Result<()> {
        self.emit_string_value_to(expr, 1, 2)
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
                let slot = *self
                    .str_slots
                    .get(&name.to_ascii_uppercase())
                    .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
                self.emit_load(ptr_reg, slot)?;
                self.emit_load(len_reg, slot + 1)?;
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
        // load left to x1/x2, save to x4/x5; load right to x1/x2 => compare (x4,x5) vs (x1,x2)
        self.emit_string_value(left)?;
        // move left ptr/len to r4/r5
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0xAA01_03E4, "mov x4, x1");
                self.emit_word(0xAA02_03E5, "mov x5, x2");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE1A0_4001, "mov r4, r1");
                self.emit_word(0xE1A0_5002, "mov r5, r2");
            }
        }
        self.emit_string_value(right)?; // right in 1,2
        let len_ne = self.new_label();
        let loop_lbl = self.new_label();
        let eq_lbl = self.new_label();
        let done_lbl = self.new_label();
        // if lengths differ -> not equal
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xEB02_00BF, "cmp x5, x2"),
            ArmMode::Arm32 => self.emit_word(0xE155_0002, "cmp r5, r2"),
        }
        self.emit_bcond_label(1, len_ne); // ne
                                          // compare bytes
        self.place_label(loop_lbl);
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0xF100_00BF, "cmp x5, #0"); // cmp x5,#0
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE355_0000, "cmp r5, #0");
            }
        }
        self.emit_bcond_label(0, eq_lbl); // eq -> all matched
                                          // load bytes
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(0x3840_1486, "ldrb w6, [x4], #1");
                self.emit_word(0x3840_1427, "ldrb w7, [x1], #1");
                self.emit_word(0x6B07_00DF, "cmp w6, w7");
            }
            ArmMode::Arm32 => {
                self.emit_word(0xE4D4_6001, "ldrb r6, [r4], #1");
                self.emit_word(0xE4D1_7001, "ldrb r7, [r1], #1");
                self.emit_word(0xE156_0007, "cmp r6, r7");
            }
        }
        self.emit_bcond_label(1, len_ne); // ne
                                          // dec len and loop
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_branch(loop_lbl);
        self.place_label(eq_lbl);
        // equal: if op==Eq and branch_if_true -> branch label; if op==Ne and !branch_if_true -> branch label
        let want_eq = (matches!(op, BinOp::Eq) && branch_if_true)
            || (matches!(op, BinOp::Ne) && !branch_if_true);
        if want_eq {
            self.emit_branch(label);
        }
        self.emit_branch(done_lbl);
        self.place_label(len_ne);
        let want_ne = (matches!(op, BinOp::Ne) && branch_if_true)
            || (matches!(op, BinOp::Eq) && !branch_if_true);
        if want_ne {
            self.emit_branch(label);
        }
        self.place_label(done_lbl);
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
            return self.emit_string_compare_branch(op, left, right, label, branch_if_true);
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
    let base: u64 = 0x400000;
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
    let code = compile_native_program_inner(&program, mode, true)?;
    link_elf(&code)
}

pub fn compile_native_program(program: &Program, mode: ArmMode) -> Result<Emitted> {
    compile_native_program_inner(program, mode, false)
}

fn compile_native_program_inner(
    program: &Program,
    mode: ArmMode,
    bare_elf: bool,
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
        for stmt in &line.statements {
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
        return_label: None,
        temp_base: slots_len,
        temp_cursor: 0,
        arrays,
        next_slot: slots_len,
        data: Vec::new(),
        data_fixups: Vec::new(),
        str_slots: c_str_slots,
    };
    let slot_count = c.next_slot as u32 + 16;
    let frame = match mode {
        ArmMode::Arm64 => slot_count * 8,
        ArmMode::Arm32 => slot_count * 4,
    };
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

    let mut definitions = Vec::new();
    for (index, line) in program.lines.iter().enumerate() {
        for stmt in &line.statements {
            if let Stmt::Def {
                name,
                params,
                is_fn,
                inline,
                ..
            } = stmt
            {
                if inline.is_some() {
                    continue;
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
    if let Some(name) = last_numeric {
        let slot = *c.slots.get(&name).unwrap();
        c.emit_load(0, slot)?;
    } else {
        c.emit_imm(0, 0)?;
    }
    match mode {
        ArmMode::Arm64 => {
            c.emit_word(
                0x9100_03FF | ((frame & 0xFFF) << 10),
                format!("add sp, sp, #{}", frame),
            );
            if bare_elf {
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
            if bare_elf {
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
            let slot = *c
                .slots
                .get(&name.to_ascii_uppercase())
                .ok_or_else(|| BasicError::new("ARM compiler: variable"))?;
            c.emit_expr(value, 0)?;
            c.emit_store(0, slot)?;
            Ok(())
        }
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && name.ends_with('$') => {
            let slot = *c
                .str_slots
                .get(&name.to_ascii_uppercase())
                .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
            match value {
                Expr::Str(text) => {
                    let offset = c.data.len();
                    c.data.extend_from_slice(text.as_bytes());
                    c.emit_adr(1, offset);
                    c.emit_imm(2, text.len() as i64)?;
                    c.emit_store_pair_slot(1, 2, slot)?;
                }
                Expr::Var(src) if src.ends_with('$') => {
                    let src_slot = *c
                        .str_slots
                        .get(&src.to_ascii_uppercase())
                        .ok_or_else(|| BasicError::new("ARM compiler: string variable"))?;
                    c.emit_load_pair_slot(1, 2, src_slot)?;
                    c.emit_store_pair_slot(1, 2, slot)?;
                }
                _ => {
                    return Err(BasicError::new(
                        "ARM compiler: unsupported string assignment",
                    ))
                }
            }
            Ok(())
        }
        Stmt::Assign {
            name,
            indices,
            value,
        } if !indices.is_empty() && indices.len() <= 2 => {
            c.emit_array_store(name, indices, value)?;
            Ok(())
        }
        Stmt::Print { items, newline } => {
            c.emit_print(items, *newline)?;
            Ok(())
        }
        Stmt::Dim(_) | Stmt::Nop | Stmt::End | Stmt::Stop => Ok(()),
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
            let next = *next_slot;
            if slots.insert(name.to_ascii_uppercase(), next).is_none() {
                *next_slot += 1;
            }
            *last_numeric = Some(name.to_ascii_uppercase());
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
            if !matches!(value, Expr::Str(_) | Expr::Var(_)) {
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
        Stmt::For { var, .. } => {
            let next = *next_slot;
            slots.entry(var.to_ascii_uppercase()).or_insert(next);
            *next_slot += 1;
        }
        Stmt::Dim(defs) => {
            for (name, dims) in defs {
                let sizes: Vec<usize> = dims
                    .iter()
                    .map(|dim| match dim {
                        Expr::Number(n) if *n >= 0.0 => Ok(*n as usize + 1),
                        _ => Err(BasicError::new("ARM compiler: DIM must be constant")),
                    })
                    .collect::<Result<_>>()?;
                let (size, stride) = match sizes.as_slice() {
                    [n] => (*n, 1),
                    [rows, cols] => (rows * cols, *cols),
                    _ => return Err(BasicError::new("ARM compiler: only 1-D/2-D arrays native")),
                };
                arrays.insert(
                    name.to_ascii_uppercase(),
                    ArraySlot {
                        base: *next_slot,
                        stride,
                    },
                );
                *next_slot += size;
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

fn compile_native_range(
    c: &mut Compiler,
    program: &Program,
    start: usize,
    end: usize,
) -> Result<()> {
    let mut index = start;
    while index < end && index < program.lines.len() {
        let line = &program.lines[index];
        let mut skip_to = None;
        for stmt in &line.statements {
            match stmt {
                Stmt::For {
                    var,
                    start,
                    end,
                    step,
                } => {
                    let next = find_native_end(program, index, NativeBlock::Next)?;
                    compile_native_for(c, program, index, next, var, start, end, step)?;
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::While(cond) => {
                    let next = find_native_end(program, index, NativeBlock::EndWhile)?;
                    let check = c.new_label();
                    let done = c.new_label();
                    c.place_label(check);
                    c.branch_if(cond, done, false)?;
                    compile_native_range(c, program, index + 1, next)?;
                    c.emit_branch(check);
                    c.place_label(done);
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::Repeat => {
                    let next = find_native_end(program, index, NativeBlock::Until)?;
                    let check = c.new_label();
                    c.place_label(check);
                    compile_native_range(c, program, index + 1, next)?;
                    if let Some(Stmt::Until(cond)) = program.lines[next].statements.first() {
                        c.branch_if(cond, check, false)?;
                    } else {
                        return Err(BasicError::new("ARM compiler: bad UNTIL"));
                    }
                    skip_to = Some(next + 1);
                    break;
                }
                Stmt::IfBlock { cond } => {
                    let (else_index, end_index) = find_native_if(program, index)?;
                    let else_label = c.new_label();
                    let end_label = c.new_label();
                    c.branch_if(cond, else_label, false)?;
                    compile_native_range(c, program, index + 1, else_index.unwrap_or(end_index))?;
                    if else_index.is_some() {
                        c.emit_branch(end_label);
                    }
                    c.place_label(else_label);
                    if let Some(else_index) = else_index {
                        compile_native_range(c, program, else_index + 1, end_index)?;
                    }
                    c.place_label(end_label);
                    skip_to = Some(end_index + 1);
                    break;
                }
                Stmt::Def { .. } => {
                    let end = find_native_def_end(program, index);
                    skip_to = Some(end + 1);
                    break;
                }
                Stmt::ReturnValue(expr) => {
                    c.emit_expr(expr, 0)?;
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
                } => {
                    let key = name.to_ascii_uppercase().replace('.', "_");
                    let Some(label) = c.procedures.get(&key).copied() else {
                        return Err(BasicError::new(format!(
                            "ARM compiler: unsupported PROC {name}"
                        )));
                    };
                    let has_ret = ret_args.iter().any(|v| v.is_some());
                    if has_ret {
                        c.emit_call_args(args)?;
                        let mut extra = 0u32;
                        for a in args {
                            extra += if c.is_string_expr(a) { 2 } else { 1 };
                        }
                        for (i, ret) in ret_args.iter().enumerate() {
                            if ret.is_some() {
                                let caller = ret.as_ref().unwrap();
                                // RETURN target can be string or numeric
                                if caller.ends_with('$') {
                                    let slot =
                                        *c.str_slots.get(&caller.to_ascii_uppercase()).ok_or_else(
                                            || BasicError::new("ARM compiler: RETURN target var"),
                                        )?;
                                    c.emit_slot_addr(extra, slot)?;
                                } else {
                                    let slot =
                                        *c.slots.get(&caller.to_ascii_uppercase()).ok_or_else(
                                            || BasicError::new("ARM compiler: RETURN target var"),
                                        )?;
                                    c.emit_slot_addr(extra, slot)?;
                                }
                                extra += 1;
                                let _ = i;
                            }
                        }
                        c.emit_call(label);
                    } else {
                        c.emit_call_args(args)?;
                        c.emit_call(label);
                    }
                }
                Stmt::Return => {
                    if let Some(label) = c.return_label {
                        c.emit_branch(label);
                    } else {
                        return Err(BasicError::new("ARM compiler: return outside function"));
                    }
                }
                Stmt::Dim(_) => {}
                Stmt::Print { items, newline } => c.emit_print(items, *newline)?,
                Stmt::Nop
                | Stmt::End
                | Stmt::Stop
                | Stmt::Next(_)
                | Stmt::EndWhile
                | Stmt::Until(_)
                | Stmt::Else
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
) -> Result<()> {
    let slot = *c
        .slots
        .get(&var.to_ascii_uppercase())
        .ok_or_else(|| BasicError::new("ARM compiler: FOR variable"))?;
    let step_value = match step {
        Some(Expr::Number(n)) => *n,
        Some(_) => return Err(BasicError::new("ARM compiler: FOR STEP must be constant")),
        None => 1.0,
    };
    c.emit_expr(start, 0)?;
    c.emit_store(0, slot)?;
    let check = c.new_label();
    let done = c.new_label();
    c.place_label(check);
    let op = if step_value >= 0.0 {
        BinOp::Gt
    } else {
        BinOp::Lt
    };
    c.emit_compare_branch(op, &Expr::Var(var.to_string()), end, done, true)?;
    compile_native_range(c, program, line_index + 1, next_index)?;
    let increment = Expr::Binary(
        BinOp::Add,
        Box::new(Expr::Var(var.to_string())),
        Box::new(Expr::Number(step_value)),
    );
    c.emit_expr(&increment, 0)?;
    c.emit_store(0, slot)?;
    c.emit_branch(check);
    c.place_label(done);
    Ok(())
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
        for stmt in &line.statements {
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

fn find_native_if(program: &Program, start: usize) -> Result<(Option<usize>, usize)> {
    let mut depth = 0i32;
    let mut else_index = None;
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in &line.statements {
            match stmt {
                Stmt::IfBlock { .. } => depth += 1,
                Stmt::Else if depth == 1 => else_index = Some(index),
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
    let saved_return = c.return_label;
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
        for stmt in &line.statements {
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
    let return_label = c.new_label();
    c.return_label = Some(return_label);
    compile_native_range(c, program, start + 1, end)?;
    c.emit_imm(0, 0)?;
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
    c.slots = saved_slots;
    c.str_slots = saved_str_slots;
    Ok(())
}

fn find_native_def_end(program: &Program, start: usize) -> usize {
    let mut depth = 0i32;
    for (index, line) in program.lines.iter().enumerate().skip(start) {
        for stmt in &line.statements {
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
