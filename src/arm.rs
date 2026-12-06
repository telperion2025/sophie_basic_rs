use crate::ast::{BinOp, Expr, UnOp};
use crate::error::{BasicError, Result};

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
            _ => {
                return Err(BasicError::new(
                    "ARM compiler: expression is not native yet",
                ))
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
