use std::collections::HashMap;

use crate::ast::{BinOp, Expr, Stmt, UnOp};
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

struct Compiler {
    mode: ArmMode,
    bytes: Vec<u8>,
    asm: Vec<String>,
    slots: HashMap<String, usize>,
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

pub fn compile_native_program(program: &Program, mode: ArmMode) -> Result<Emitted> {
    let mut slots = HashMap::new();
    let mut last_numeric = None;
    for line in &program.lines {
        for stmt in &line.statements {
            if let Stmt::Assign {
                name,
                indices,
                value,
            } = stmt
            {
                if indices.is_empty() && !name.ends_with('$') {
                    let next = slots.len();
                    slots.entry(name.to_ascii_uppercase()).or_insert(next);
                    last_numeric = Some(name.to_ascii_uppercase());
                    if !matches!(
                        value,
                        Expr::Number(_) | Expr::Var(_) | Expr::Unary(_, _) | Expr::Binary(_, _, _)
                    ) {
                        return Err(BasicError::new(
                            "ARM compiler: unsupported assignment expression",
                        ));
                    }
                }
            }
        }
    }
    if slots.is_empty() {
        return Err(BasicError::new("ARM compiler: no numeric assignments"));
    }
    let mut c = Compiler {
        mode,
        bytes: Vec::new(),
        asm: Vec::new(),
        slots,
    };
    let slot_count = c.slots.len() as u32;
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

    for line in &program.lines {
        for stmt in &line.statements {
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
                }
                Stmt::Nop | Stmt::End | Stmt::Stop => {}
                _ => return Err(BasicError::new("ARM compiler: statement is not native yet")),
            }
        }
    }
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
            c.emit_word(0xD65F_03C0, "ret");
        }
        ArmMode::Arm32 => {
            c.emit_word(
                0xE28D_D000 | (frame & 0xFFF),
                format!("add sp, sp, #{}", frame),
            );
            c.emit_word(0xE12F_FF1E, "bx lr");
        }
    }
    Ok(Emitted {
        mode,
        bytes: c.bytes,
        asm: c.asm,
    })
}
