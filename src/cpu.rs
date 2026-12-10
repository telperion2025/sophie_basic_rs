//! CPU emulation boundary for non-ARM targets.
//!
//! The native compiler emits genuine ARM32/AArch64 machine code; every other
//! CPU is reached only through emulation behind this trait. This module
//! provides the boundary plus a MOS 6502 core (binary arithmetic only:
//! decimal mode executes as binary, matching the integer model elsewhere).

use alloc::string::{String, ToString};

/// A byte-addressable CPU with a register file and single-step execution.
pub trait Cpu {
    fn read(&self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, value: u8);
    fn load_bytes(&mut self, addr: u16, bytes: &[u8]) {
        for (offset, byte) in bytes.iter().enumerate() {
            self.write(addr.wrapping_add(offset as u16), *byte);
        }
    }
    /// Executes one instruction. Returns `false` when the CPU has halted
    /// (BRK executed or an unimplemented opcode was encountered).
    fn step(&mut self) -> bool;
    /// Steps until halt or `max_steps`, returning the steps executed.
    fn run(&mut self, max_steps: u64) -> u64 {
        let mut steps = 0u64;
        while steps < max_steps && self.step() {
            steps += 1;
        }
        steps
    }
    fn is_halted(&self) -> bool;
}

const FLAG_C: u8 = 0x01;
const FLAG_Z: u8 = 0x02;
const FLAG_I: u8 = 0x04;
const FLAG_D: u8 = 0x08;
const FLAG_B: u8 = 0x10;
const FLAG_U: u8 = 0x20;
const FLAG_V: u8 = 0x40;
const FLAG_N: u8 = 0x80;

/// MOS 6502 with 64 KiB of flat RAM.
/// Reset state: A/X/Y = 0, SP = 0xFD, status = U|I, PC = 0.
#[derive(Debug)]
pub struct Mos6502 {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    status: u8,
    halted: bool,
    memory: alloc::vec::Vec<u8>,
}

impl Default for Mos6502 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mos6502 {
    pub fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            status: FLAG_U | FLAG_I,
            halted: false,
            memory: alloc::vec![0; 64 * 1024],
        }
    }

    pub fn with_memory(memory: alloc::vec::Vec<u8>, pc: u16) -> Self {
        let mut cpu = Self::new();
        cpu.memory = memory;
        cpu.pc = pc;
        cpu
    }

    pub fn into_memory(self) -> alloc::vec::Vec<u8> {
        self.memory
    }

    pub fn status(&self) -> u8 {
        self.status | FLAG_U
    }

    pub fn set_pc(&mut self, pc: u16) {
        self.pc = pc;
    }

    fn flag(&self, mask: u8) -> bool {
        self.status & mask != 0
    }

    fn set_flag(&mut self, mask: u8, value: bool) {
        if value {
            self.status |= mask;
        } else {
            self.status &= !mask;
        }
    }

    fn set_nz(&mut self, value: u8) {
        self.set_flag(FLAG_N, value & 0x80 != 0);
        self.set_flag(FLAG_Z, value == 0);
    }

    fn fetch(&mut self) -> u8 {
        let value = self.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self) -> u16 {
        let lo = self.fetch() as u16;
        let hi = self.fetch() as u16;
        lo | (hi << 8)
    }

    fn push(&mut self, value: u8) {
        self.write(0x100 | self.sp as u16, value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pull(&mut self) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        self.read(0x100 | self.sp as u16)
    }

    fn adc(&mut self, value: u8) {
        let sum = self.a as u16 + value as u16 + self.flag(FLAG_C) as u16;
        let result = sum as u8;
        self.set_flag(FLAG_C, sum > 0xFF);
        self.set_flag(FLAG_V, (!(self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.a = result;
        self.set_nz(self.a);
    }

    fn sbc(&mut self, value: u8) {
        let diff = self.a as i16 - value as i16 - (1 - self.flag(FLAG_C) as i16);
        let result = diff as u8;
        self.set_flag(FLAG_C, diff >= 0);
        self.set_flag(FLAG_V, ((self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.a = result;
        self.set_nz(self.a);
    }

    fn compare(&mut self, reg: u8, value: u8) {
        let result = reg.wrapping_sub(value);
        self.set_flag(FLAG_C, reg >= value);
        self.set_nz(result);
    }

    fn shift(&mut self, op: ShiftOp, value: u8) -> u8 {
        let (result, carry) = match op {
            ShiftOp::Asl => {
                self.set_flag(FLAG_C, value & 0x80 != 0);
                (value << 1, value & 0x80 != 0)
            }
            ShiftOp::Lsr => {
                self.set_flag(FLAG_C, value & 0x01 != 0);
                (value >> 1, value & 0x01 != 0)
            }
            ShiftOp::Rol => {
                let carry = self.flag(FLAG_C);
                self.set_flag(FLAG_C, value & 0x80 != 0);
                ((value << 1) | carry as u8, value & 0x80 != 0)
            }
            ShiftOp::Ror => {
                let carry = self.flag(FLAG_C);
                self.set_flag(FLAG_C, value & 0x01 != 0);
                ((value >> 1) | ((carry as u8) << 7), value & 0x01 != 0)
            }
        };
        let _ = carry;
        self.set_nz(result);
        result
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShiftOp {
    Asl,
    Lsr,
    Rol,
    Ror,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Imm,
    Zp,
    Zpx,
    Zpy,
    Abs,
    AbsX,
    AbsY,
    Izx,
    Izy,
    Acc,
    Impl,
    Ind,
    Rel,
}

impl Cpu for Mos6502 {
    fn read(&self, addr: u16) -> u8 {
        self.memory[addr as usize]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.memory[addr as usize] = value;
    }

    fn is_halted(&self) -> bool {
        self.halted
    }

    fn step(&mut self) -> bool {
        if self.halted {
            return false;
        }
        let opcode = self.fetch();
        // ALU group: aaabbbcc with cc=01 (ORA/AND/EOR/ADC/STA/LDA/CMP/SBC).
        if opcode & 0x03 == 0x01 {
            let mode = match (opcode >> 2) & 0x07 {
                0 => Mode::Izx,
                1 => Mode::Zp,
                2 => Mode::Imm,
                3 => Mode::Abs,
                4 => Mode::Izy,
                5 => Mode::Zpx,
                6 => Mode::AbsY,
                _ => Mode::AbsX,
            };
            if opcode >> 5 == 4 && mode == Mode::Imm {
                // STA immediate does not exist.
                self.halted = true;
                return false;
            }
            let addr = if mode == Mode::Imm {
                0
            } else {
                self.address(mode)
            };
            let value = if mode == Mode::Imm {
                self.fetch()
            } else {
                self.read(addr)
            };
            match opcode >> 5 {
                0 => {
                    self.a |= value;
                    self.set_nz(self.a);
                }
                1 => {
                    self.a &= value;
                    self.set_nz(self.a);
                }
                2 => {
                    self.a ^= value;
                    self.set_nz(self.a);
                }
                3 => {
                    self.adc(value);
                }
                4 => {
                    let stored = self.a;
                    self.write(addr, stored);
                }
                5 => {
                    self.a = value;
                    self.set_nz(self.a);
                }
                6 => {
                    self.compare(self.a, value);
                }
                _ => {
                    self.sbc(value);
                }
            }
            return true;
        }
        let (op, mode) = match opcode {
            0x00 => return self.brk(),
            0xEA => (Op::Nop, Mode::Impl),
            0xA2 => (Op::Ldx, Mode::Imm),
            0xA6 => (Op::Ldx, Mode::Zp),
            0xB6 => (Op::Ldx, Mode::Zpy),
            0xAE => (Op::Ldx, Mode::Abs),
            0xBE => (Op::Ldx, Mode::AbsY),
            0xA0 => (Op::Ldy, Mode::Imm),
            0xA4 => (Op::Ldy, Mode::Zp),
            0xB4 => (Op::Ldy, Mode::Zpx),
            0xAC => (Op::Ldy, Mode::Abs),
            0xBC => (Op::Ldy, Mode::AbsX),
            0x86 => (Op::Stx, Mode::Zp),
            0x96 => (Op::Stx, Mode::Zpy),
            0x8E => (Op::Stx, Mode::Abs),
            0x84 => (Op::Sty, Mode::Zp),
            0x94 => (Op::Sty, Mode::Zpx),
            0x8C => (Op::Sty, Mode::Abs),
            0xE0 => (Op::Cpx, Mode::Imm),
            0xE4 => (Op::Cpx, Mode::Zp),
            0xEC => (Op::Cpx, Mode::Abs),
            0xC0 => (Op::Cpy, Mode::Imm),
            0xC4 => (Op::Cpy, Mode::Zp),
            0xCC => (Op::Cpy, Mode::Abs),
            0x24 => (Op::Bit, Mode::Zp),
            0x2C => (Op::Bit, Mode::Abs),
            0xE6 => (Op::Inc, Mode::Zp),
            0xF6 => (Op::Inc, Mode::Zpx),
            0xEE => (Op::Inc, Mode::Abs),
            0xFE => (Op::Inc, Mode::AbsX),
            0xC6 => (Op::Dec, Mode::Zp),
            0xD6 => (Op::Dec, Mode::Zpx),
            0xCE => (Op::Dec, Mode::Abs),
            0xDE => (Op::Dec, Mode::AbsX),
            0x0A => (Op::Asl, Mode::Acc),
            0x06 => (Op::Asl, Mode::Zp),
            0x16 => (Op::Asl, Mode::Zpx),
            0x0E => (Op::Asl, Mode::Abs),
            0x1E => (Op::Asl, Mode::AbsX),
            0x4A => (Op::Lsr, Mode::Acc),
            0x46 => (Op::Lsr, Mode::Zp),
            0x56 => (Op::Lsr, Mode::Zpx),
            0x4E => (Op::Lsr, Mode::Abs),
            0x5E => (Op::Lsr, Mode::AbsX),
            0x2A => (Op::Rol, Mode::Acc),
            0x26 => (Op::Rol, Mode::Zp),
            0x36 => (Op::Rol, Mode::Zpx),
            0x2E => (Op::Rol, Mode::Abs),
            0x3E => (Op::Rol, Mode::AbsX),
            0x6A => (Op::Ror, Mode::Acc),
            0x66 => (Op::Ror, Mode::Zp),
            0x76 => (Op::Ror, Mode::Zpx),
            0x6E => (Op::Ror, Mode::Abs),
            0x7E => (Op::Ror, Mode::AbsX),
            0x10 => (Op::Bpl, Mode::Rel),
            0x30 => (Op::Bmi, Mode::Rel),
            0x50 => (Op::Bvc, Mode::Rel),
            0x70 => (Op::Bvs, Mode::Rel),
            0x90 => (Op::Bcc, Mode::Rel),
            0xB0 => (Op::Bcs, Mode::Rel),
            0xD0 => (Op::Bne, Mode::Rel),
            0xF0 => (Op::Beq, Mode::Rel),
            0x4C => (Op::Jmp, Mode::Abs),
            0x6C => (Op::Jmp, Mode::Ind),
            0x20 => (Op::Jsr, Mode::Abs),
            0x60 => (Op::Rts, Mode::Impl),
            0x40 => (Op::Rti, Mode::Impl),
            0x48 => (Op::Pha, Mode::Impl),
            0x68 => (Op::Pla, Mode::Impl),
            0x08 => (Op::Php, Mode::Impl),
            0x28 => (Op::Plp, Mode::Impl),
            0xAA => (Op::Tax, Mode::Impl),
            0xA8 => (Op::Tay, Mode::Impl),
            0x8A => (Op::Txa, Mode::Impl),
            0x98 => (Op::Tya, Mode::Impl),
            0xBA => (Op::Tsx, Mode::Impl),
            0x9A => (Op::Txs, Mode::Impl),
            0xE8 => (Op::Inx, Mode::Impl),
            0xC8 => (Op::Iny, Mode::Impl),
            0xCA => (Op::Dex, Mode::Impl),
            0x88 => (Op::Dey, Mode::Impl),
            0x18 => (Op::Clc, Mode::Impl),
            0x38 => (Op::Sec, Mode::Impl),
            0x58 => (Op::Cli, Mode::Impl),
            0x78 => (Op::Sei, Mode::Impl),
            0xB8 => (Op::Clv, Mode::Impl),
            0xD8 => (Op::Cld, Mode::Impl),
            0xF8 => (Op::Sed, Mode::Impl),
            _ => {
                self.halted = true;
                return false;
            }
        };
        self.execute(op, mode);
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Nop,
    Ldx,
    Ldy,
    Stx,
    Sty,
    Cpx,
    Cpy,
    Bit,
    Inc,
    Dec,
    Asl,
    Lsr,
    Rol,
    Ror,
    Bpl,
    Bmi,
    Bvc,
    Bvs,
    Bcc,
    Bcs,
    Bne,
    Beq,
    Jmp,
    Jsr,
    Rts,
    Rti,
    Pha,
    Pla,
    Php,
    Plp,
    Tax,
    Tay,
    Txa,
    Tya,
    Tsx,
    Txs,
    Inx,
    Iny,
    Dex,
    Dey,
    Clc,
    Sec,
    Cli,
    Sei,
    Clv,
    Cld,
    Sed,
}

impl Mos6502 {
    fn brk(&mut self) -> bool {
        self.halted = true;
        false
    }

    fn address(&mut self, mode: Mode) -> u16 {
        match mode {
            Mode::Imm | Mode::Acc | Mode::Impl => 0,
            Mode::Zp => self.fetch() as u16,
            Mode::Zpx => self.fetch().wrapping_add(self.x) as u16,
            Mode::Zpy => self.fetch().wrapping_add(self.y) as u16,
            Mode::Abs => self.fetch16(),
            Mode::AbsX => self.fetch16().wrapping_add(self.x as u16),
            Mode::AbsY => self.fetch16().wrapping_add(self.y as u16),
            Mode::Izx => {
                let ptr = self.fetch().wrapping_add(self.x);
                (self.read(ptr as u16) as u16)
                    | ((self.read(ptr.wrapping_add(1) as u16) as u16) << 8)
            }
            Mode::Izy => {
                let ptr = self.fetch();
                let base = (self.read(ptr as u16) as u16)
                    | ((self.read(ptr.wrapping_add(1) as u16) as u16) << 8);
                base.wrapping_add(self.y as u16)
            }
            Mode::Ind => {
                let ptr = self.fetch16();
                let lo = self.read(ptr) as u16;
                // NMOS 6502 wraps the high byte within the page.
                let hi_addr = (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF);
                lo | ((self.read(hi_addr) as u16) << 8)
            }
            Mode::Rel => 0,
        }
    }

    fn execute(&mut self, op: Op, mode: Mode) {
        match op {
            Op::Nop => {}
            Op::Tax => {
                self.x = self.a;
                self.set_nz(self.x);
            }
            Op::Tay => {
                self.y = self.a;
                self.set_nz(self.y);
            }
            Op::Txa => {
                self.a = self.x;
                self.set_nz(self.a);
            }
            Op::Tya => {
                self.a = self.y;
                self.set_nz(self.a);
            }
            Op::Tsx => {
                self.x = self.sp;
                self.set_nz(self.x);
            }
            Op::Txs => {
                self.sp = self.x;
            }
            Op::Inx => {
                self.x = self.x.wrapping_add(1);
                self.set_nz(self.x);
            }
            Op::Iny => {
                self.y = self.y.wrapping_add(1);
                self.set_nz(self.y);
            }
            Op::Dex => {
                self.x = self.x.wrapping_sub(1);
                self.set_nz(self.x);
            }
            Op::Dey => {
                self.y = self.y.wrapping_sub(1);
                self.set_nz(self.y);
            }
            Op::Clc => self.set_flag(FLAG_C, false),
            Op::Sec => self.set_flag(FLAG_C, true),
            Op::Cli => self.set_flag(FLAG_I, false),
            Op::Sei => self.set_flag(FLAG_I, true),
            Op::Clv => self.set_flag(FLAG_V, false),
            Op::Cld => self.set_flag(FLAG_D, false),
            Op::Sed => self.set_flag(FLAG_D, true),
            Op::Pha => {
                let value = self.a;
                self.push(value);
            }
            Op::Php => {
                let value = self.status | FLAG_B | FLAG_U;
                self.push(value);
            }
            Op::Pla => {
                self.a = self.pull();
                self.set_nz(self.a);
            }
            Op::Plp => {
                self.status = self.pull() | FLAG_U;
            }
            Op::Rts => {
                let lo = self.pull() as u16;
                let hi = self.pull() as u16;
                self.pc = ((hi << 8) | lo).wrapping_add(1);
            }
            Op::Rti => {
                self.status = self.pull() | FLAG_U;
                let lo = self.pull() as u16;
                let hi = self.pull() as u16;
                self.pc = (hi << 8) | lo;
            }
            Op::Jsr => {
                let target = self.fetch16();
                let ret = self.pc.wrapping_sub(1);
                self.push((ret >> 8) as u8);
                self.push(ret as u8);
                self.pc = target;
            }
            Op::Jmp => {
                self.pc = self.address(mode);
            }
            Op::Bpl | Op::Bmi | Op::Bvc | Op::Bvs | Op::Bcc | Op::Bcs | Op::Bne | Op::Beq => {
                let offset = self.fetch() as i8;
                let taken = match op {
                    Op::Bpl => !self.flag(FLAG_N),
                    Op::Bmi => self.flag(FLAG_N),
                    Op::Bvc => !self.flag(FLAG_V),
                    Op::Bvs => self.flag(FLAG_V),
                    Op::Bcc => !self.flag(FLAG_C),
                    Op::Bcs => self.flag(FLAG_C),
                    Op::Bne => !self.flag(FLAG_Z),
                    _ => self.flag(FLAG_Z),
                };
                if taken {
                    self.pc = self.pc.wrapping_add(offset as u16);
                }
            }
            Op::Ldx => {
                let value = self.operand(mode);
                self.x = value;
                self.set_nz(value);
            }
            Op::Ldy => {
                let value = self.operand(mode);
                self.y = value;
                self.set_nz(value);
            }
            Op::Stx => {
                let addr = self.address(mode);
                let value = self.x;
                self.write(addr, value);
            }
            Op::Sty => {
                let addr = self.address(mode);
                let value = self.y;
                self.write(addr, value);
            }
            Op::Cpx => {
                let value = self.operand(mode);
                self.compare(self.x, value);
            }
            Op::Cpy => {
                let value = self.operand(mode);
                self.compare(self.y, value);
            }
            Op::Bit => {
                let addr = self.address(mode);
                let value = self.read(addr);
                self.set_flag(FLAG_Z, self.a & value == 0);
                self.set_flag(FLAG_N, value & 0x80 != 0);
                self.set_flag(FLAG_V, value & 0x40 != 0);
            }
            Op::Inc => {
                let addr = self.address(mode);
                let value = self.read(addr).wrapping_add(1);
                self.write(addr, value);
                self.set_nz(value);
            }
            Op::Dec => {
                let addr = self.address(mode);
                let value = self.read(addr).wrapping_sub(1);
                self.write(addr, value);
                self.set_nz(value);
            }
            Op::Asl | Op::Lsr | Op::Rol | Op::Ror => {
                let shift = match op {
                    Op::Asl => ShiftOp::Asl,
                    Op::Lsr => ShiftOp::Lsr,
                    Op::Rol => ShiftOp::Rol,
                    _ => ShiftOp::Ror,
                };
                if mode == Mode::Acc {
                    self.a = self.shift(shift, self.a);
                } else {
                    let addr = self.address(mode);
                    let value = self.shift(shift, self.read(addr));
                    self.write(addr, value);
                }
            }
        }
    }

    fn operand(&mut self, mode: Mode) -> u8 {
        match mode {
            Mode::Imm => self.fetch(),
            _ => {
                let addr = self.address(mode);
                self.read(addr)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum AddrVal {
    Num(u16),
    Label(alloc::string::String),
}

#[derive(Debug, Clone, PartialEq)]
enum RawOperand {
    Empty,
    Acc,
    Imm(u16),
    Addr(AddrVal),
    AddrX(AddrVal),
    AddrY(AddrVal),
    Izx(AddrVal),
    Izy(AddrVal),
    Ind(AddrVal),
}

fn bad_operands(mnemonic: &str) -> alloc::string::String {
    alloc::format!("bad operands for {mnemonic}")
}

fn parse_operand_number(text: &str) -> Option<u16> {
    let (radix, digits) = if let Some(hex) = text.strip_prefix('$') {
        (16, hex)
    } else if let Some(bin) = text.strip_prefix('%') {
        (2, bin)
    } else if let Some(hex) = text.strip_prefix("0X").or_else(|| text.strip_prefix("0x")) {
        (16, hex)
    } else {
        (10, text)
    };
    if digits.is_empty() {
        return None;
    }
    u32::from_str_radix(digits, radix)
        .ok()
        .filter(|v| *v <= 0xFFFF)
        .map(|v| v as u16)
}

fn classify_addr_val(text: &str) -> Option<AddrVal> {
    if text.is_empty() {
        return None;
    }
    let first = text.chars().next().unwrap();
    if first.is_ascii_digit() || first == '$' || first == '%' {
        parse_operand_number(text).map(AddrVal::Num)
    } else if first.is_ascii_alphabetic() || first == '_' {
        if text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            Some(AddrVal::Label(text.to_string()))
        } else {
            None
        }
    } else {
        None
    }
}

fn parse_raw_operand(mnemonic: &str, operand: &str) -> Option<RawOperand> {
    if operand.is_empty() {
        return Some(RawOperand::Empty);
    }
    if operand == "A" && matches!(mnemonic, "ASL" | "LSR" | "ROL" | "ROR") {
        return Some(RawOperand::Acc);
    }
    if let Some(imm) = operand.strip_prefix('#') {
        return parse_operand_number(imm).map(RawOperand::Imm);
    }
    if operand.starts_with('(') {
        if let Some(inner) = operand.strip_suffix("),X") {
            let inner = inner.strip_prefix('(')?;
            return classify_addr_val(inner).map(RawOperand::Izx);
        }
        if let Some(inner) = operand.strip_suffix("),Y") {
            let inner = inner.strip_prefix('(')?;
            return classify_addr_val(inner).map(RawOperand::Izy);
        }
        if let Some(inner) = operand.strip_suffix(')') {
            let inner = inner.strip_prefix('(')?;
            return classify_addr_val(inner).map(RawOperand::Ind);
        }
        return None;
    }
    if let Some(inner) = operand.strip_suffix(",X") {
        return classify_addr_val(inner).map(RawOperand::AddrX);
    }
    if let Some(inner) = operand.strip_suffix(",Y") {
        return classify_addr_val(inner).map(RawOperand::AddrY);
    }
    classify_addr_val(operand).map(RawOperand::Addr)
}

fn resolve_mode(mnemonic: &str, raw: &RawOperand) -> Option<Mode> {
    let is_branch = matches!(
        mnemonic,
        "BPL" | "BMI" | "BVC" | "BVS" | "BCC" | "BCS" | "BNE" | "BEQ"
    );
    if is_branch {
        return match raw {
            RawOperand::Addr(_) => Some(Mode::Rel),
            _ => None,
        };
    }
    if mnemonic == "JMP" {
        return match raw {
            RawOperand::Addr(_) => Some(Mode::Abs),
            RawOperand::Ind(_) => Some(Mode::Ind),
            _ => None,
        };
    }
    if mnemonic == "JSR" {
        return match raw {
            RawOperand::Addr(_) => Some(Mode::Abs),
            _ => None,
        };
    }
    let implied = matches!(
        mnemonic,
        "BRK"
            | "NOP"
            | "CLC"
            | "CLD"
            | "CLI"
            | "CLV"
            | "SEC"
            | "SED"
            | "SEI"
            | "PHA"
            | "PHP"
            | "PLA"
            | "PLP"
            | "RTI"
            | "RTS"
            | "TAX"
            | "TAY"
            | "TSX"
            | "TXA"
            | "TXS"
            | "TYA"
            | "INX"
            | "INY"
            | "DEX"
            | "DEY"
    );
    if implied {
        return match raw {
            RawOperand::Empty => Some(Mode::Impl),
            _ => None,
        };
    }
    let is_shift = matches!(mnemonic, "ASL" | "LSR" | "ROL" | "ROR");
    match raw {
        RawOperand::Acc if is_shift => Some(Mode::Acc),
        RawOperand::Imm(_) => Some(Mode::Imm),
        RawOperand::Addr(AddrVal::Label(_)) => Some(Mode::Abs),
        RawOperand::Addr(AddrVal::Num(v)) => Some(if *v <= 0xFF { Mode::Zp } else { Mode::Abs }),
        RawOperand::AddrX(AddrVal::Label(_)) => Some(Mode::AbsX),
        RawOperand::AddrX(AddrVal::Num(v)) => Some(if *v <= 0xFF { Mode::Zpx } else { Mode::AbsX }),
        RawOperand::AddrY(AddrVal::Label(_)) => Some(Mode::AbsY),
        RawOperand::AddrY(AddrVal::Num(v)) => Some(if *v <= 0xFF { Mode::Zpy } else { Mode::AbsY }),
        RawOperand::Izx(_) => Some(Mode::Izx),
        RawOperand::Izy(_) => Some(Mode::Izy),
        RawOperand::Ind(_) => Some(Mode::Ind),
        _ => None,
    }
}

fn mode_size(mode: Mode) -> usize {
    match mode {
        Mode::Impl | Mode::Acc => 1,
        Mode::Imm | Mode::Zp | Mode::Zpx | Mode::Zpy | Mode::Izx | Mode::Izy | Mode::Rel => 2,
        Mode::Abs | Mode::AbsX | Mode::AbsY | Mode::Ind => 3,
    }
}

fn opcode_for(mnemonic: &str, mode: Mode) -> Option<u8> {
    use Mode::*;
    let byte = match (mnemonic, mode) {
        ("ORA", Imm) => 0x09,
        ("ORA", Zp) => 0x05,
        ("ORA", Zpx) => 0x15,
        ("ORA", Abs) => 0x0D,
        ("ORA", AbsX) => 0x1D,
        ("ORA", AbsY) => 0x19,
        ("ORA", Izx) => 0x01,
        ("ORA", Izy) => 0x11,
        ("AND", Imm) => 0x29,
        ("AND", Zp) => 0x25,
        ("AND", Zpx) => 0x35,
        ("AND", Abs) => 0x2D,
        ("AND", AbsX) => 0x3D,
        ("AND", AbsY) => 0x39,
        ("AND", Izx) => 0x21,
        ("AND", Izy) => 0x31,
        ("EOR", Imm) => 0x49,
        ("EOR", Zp) => 0x45,
        ("EOR", Zpx) => 0x55,
        ("EOR", Abs) => 0x4D,
        ("EOR", AbsX) => 0x5D,
        ("EOR", AbsY) => 0x59,
        ("EOR", Izx) => 0x41,
        ("EOR", Izy) => 0x51,
        ("ADC", Imm) => 0x69,
        ("ADC", Zp) => 0x65,
        ("ADC", Zpx) => 0x75,
        ("ADC", Abs) => 0x6D,
        ("ADC", AbsX) => 0x7D,
        ("ADC", AbsY) => 0x79,
        ("ADC", Izx) => 0x61,
        ("ADC", Izy) => 0x71,
        ("LDA", Imm) => 0xA9,
        ("LDA", Zp) => 0xA5,
        ("LDA", Zpx) => 0xB5,
        ("LDA", Abs) => 0xAD,
        ("LDA", AbsX) => 0xBD,
        ("LDA", AbsY) => 0xB9,
        ("LDA", Izx) => 0xA1,
        ("LDA", Izy) => 0xB1,
        ("CMP", Imm) => 0xC9,
        ("CMP", Zp) => 0xC5,
        ("CMP", Zpx) => 0xD5,
        ("CMP", Abs) => 0xCD,
        ("CMP", AbsX) => 0xDD,
        ("CMP", AbsY) => 0xD9,
        ("CMP", Izx) => 0xC1,
        ("CMP", Izy) => 0xD1,
        ("SBC", Imm) => 0xE9,
        ("SBC", Zp) => 0xE5,
        ("SBC", Zpx) => 0xF5,
        ("SBC", Abs) => 0xED,
        ("SBC", AbsX) => 0xFD,
        ("SBC", AbsY) => 0xF9,
        ("SBC", Izx) => 0xE1,
        ("SBC", Izy) => 0xF1,
        ("STA", Zp) => 0x85,
        ("STA", Zpx) => 0x95,
        ("STA", Abs) => 0x8D,
        ("STA", AbsX) => 0x9D,
        ("STA", AbsY) => 0x99,
        ("STA", Izx) => 0x81,
        ("STA", Izy) => 0x91,
        ("LDX", Imm) => 0xA2,
        ("LDX", Zp) => 0xA6,
        ("LDX", Zpy) => 0xB6,
        ("LDX", Abs) => 0xAE,
        ("LDX", AbsY) => 0xBE,
        ("LDY", Imm) => 0xA0,
        ("LDY", Zp) => 0xA4,
        ("LDY", Zpx) => 0xB4,
        ("LDY", Abs) => 0xAC,
        ("LDY", AbsX) => 0xBC,
        ("STX", Zp) => 0x86,
        ("STX", Zpy) => 0x96,
        ("STX", Abs) => 0x8E,
        ("STY", Zp) => 0x84,
        ("STY", Zpx) => 0x94,
        ("STY", Abs) => 0x8C,
        ("CPX", Imm) => 0xE0,
        ("CPX", Zp) => 0xE4,
        ("CPX", Abs) => 0xEC,
        ("CPY", Imm) => 0xC0,
        ("CPY", Zp) => 0xC4,
        ("CPY", Abs) => 0xCC,
        ("BIT", Zp) => 0x24,
        ("BIT", Abs) => 0x2C,
        ("INC", Zp) => 0xE6,
        ("INC", Zpx) => 0xF6,
        ("INC", Abs) => 0xEE,
        ("INC", AbsX) => 0xFE,
        ("DEC", Zp) => 0xC6,
        ("DEC", Zpx) => 0xD6,
        ("DEC", Abs) => 0xCE,
        ("DEC", AbsX) => 0xDE,
        ("ASL", Acc) => 0x0A,
        ("ASL", Zp) => 0x06,
        ("ASL", Zpx) => 0x16,
        ("ASL", Abs) => 0x0E,
        ("ASL", AbsX) => 0x1E,
        ("LSR", Acc) => 0x4A,
        ("LSR", Zp) => 0x46,
        ("LSR", Zpx) => 0x56,
        ("LSR", Abs) => 0x4E,
        ("LSR", AbsX) => 0x5E,
        ("ROL", Acc) => 0x2A,
        ("ROL", Zp) => 0x26,
        ("ROL", Zpx) => 0x36,
        ("ROL", Abs) => 0x2E,
        ("ROL", AbsX) => 0x3E,
        ("ROR", Acc) => 0x6A,
        ("ROR", Zp) => 0x66,
        ("ROR", Zpx) => 0x76,
        ("ROR", Abs) => 0x6E,
        ("ROR", AbsX) => 0x7E,
        ("JMP", Abs) => 0x4C,
        ("JMP", Ind) => 0x6C,
        ("JSR", Abs) => 0x20,
        ("BPL", Rel) => 0x10,
        ("BMI", Rel) => 0x30,
        ("BVC", Rel) => 0x50,
        ("BVS", Rel) => 0x70,
        ("BCC", Rel) => 0x90,
        ("BCS", Rel) => 0xB0,
        ("BNE", Rel) => 0xD0,
        ("BEQ", Rel) => 0xF0,
        ("BRK", Impl) => 0x00,
        ("NOP", Impl) => 0xEA,
        ("CLC", Impl) => 0x18,
        ("CLD", Impl) => 0xD8,
        ("CLI", Impl) => 0x58,
        ("CLV", Impl) => 0xB8,
        ("SEC", Impl) => 0x38,
        ("SED", Impl) => 0xF8,
        ("SEI", Impl) => 0x78,
        ("PHA", Impl) => 0x48,
        ("PHP", Impl) => 0x08,
        ("PLA", Impl) => 0x68,
        ("PLP", Impl) => 0x28,
        ("RTI", Impl) => 0x40,
        ("RTS", Impl) => 0x60,
        ("TAX", Impl) => 0xAA,
        ("TAY", Impl) => 0xA8,
        ("TSX", Impl) => 0xBA,
        ("TXA", Impl) => 0x8A,
        ("TXS", Impl) => 0x9A,
        ("TYA", Impl) => 0x98,
        ("INX", Impl) => 0xE8,
        ("INY", Impl) => 0xC8,
        ("DEX", Impl) => 0xCA,
        ("DEY", Impl) => 0x88,
        _ => return None,
    };
    Some(byte)
}

struct ParsedLine {
    label: Option<alloc::string::String>,
    mnemonic: alloc::string::String,
    raw: RawOperand,
    mode: Mode,
    opcode: u8,
}

/// Assembles 6502 source lines (whitespace-insensitive, `;` comments,
/// `label:` definitions, `$hex`/`%bin`/decimal operands) at `base`.
pub fn assemble_6502(
    lines: &[alloc::string::String],
    base: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    let mut parsed: Vec<ParsedLine> = Vec::new();
    for line in lines {
        let without_comment = line.split(';').next().unwrap_or("");
        let compact: String = without_comment
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if compact.is_empty() {
            continue;
        }
        let (label, rest) = match compact.split_once(':') {
            Some((label, rest)) => (Some(label.to_string()), rest),
            None => (None, compact.as_str()),
        };
        if rest.is_empty() {
            parsed.push(ParsedLine {
                label,
                mnemonic: String::new(),
                raw: RawOperand::Empty,
                mode: Mode::Impl,
                opcode: 0,
            });
            continue;
        }
        if rest.len() < 3 || !rest[..3].chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(format!("bad operands for {rest}"));
        }
        let mnemonic = rest[..3].to_string();
        let operand_text = &rest[3..];
        let raw =
            parse_raw_operand(&mnemonic, operand_text).ok_or_else(|| bad_operands(&mnemonic))?;
        let mode = resolve_mode(&mnemonic, &raw).ok_or_else(|| bad_operands(&mnemonic))?;
        let opcode = opcode_for(&mnemonic, mode).ok_or_else(|| bad_operands(&mnemonic))?;
        parsed.push(ParsedLine {
            label,
            mnemonic,
            raw,
            mode,
            opcode,
        });
    }

    let mut labels: BTreeMap<String, u16> = BTreeMap::new();
    let mut pc = base;
    for line in &parsed {
        if let Some(label) = &line.label {
            if labels.insert(label.clone(), pc).is_some() {
                return Err(format!("duplicate label {label}"));
            }
        }
        if !line.mnemonic.is_empty() {
            pc = pc.wrapping_add(mode_size(line.mode) as u16);
        }
    }

    let resolve = |value: &AddrVal, mnemonic: &str| -> Result<u16, String> {
        match value {
            AddrVal::Num(n) => Ok(*n),
            AddrVal::Label(name) => labels
                .get(name)
                .copied()
                .ok_or_else(|| format!("unknown label {name} for {mnemonic}")),
        }
    };

    let mut out: Vec<u8> = Vec::new();
    let mut pc = base;
    for line in &parsed {
        if line.mnemonic.is_empty() {
            continue;
        }
        out.push(line.opcode);
        match line.mode {
            Mode::Impl | Mode::Acc => {}
            Mode::Imm => {
                if let RawOperand::Imm(v) = line.raw {
                    out.push(v as u8);
                }
            }
            Mode::Zp | Mode::Zpx | Mode::Zpy | Mode::Izx | Mode::Izy => {
                let value = match &line.raw {
                    RawOperand::Addr(v)
                    | RawOperand::AddrX(v)
                    | RawOperand::AddrY(v)
                    | RawOperand::Izx(v)
                    | RawOperand::Izy(v) => resolve(v, &line.mnemonic)?,
                    _ => return Err(bad_operands(&line.mnemonic)),
                };
                if value > 0xFF {
                    return Err(bad_operands(&line.mnemonic));
                }
                out.push(value as u8);
            }
            Mode::Abs | Mode::AbsX | Mode::AbsY | Mode::Ind => {
                let value = match &line.raw {
                    RawOperand::Addr(v)
                    | RawOperand::AddrX(v)
                    | RawOperand::AddrY(v)
                    | RawOperand::Ind(v) => resolve(v, &line.mnemonic)?,
                    _ => return Err(bad_operands(&line.mnemonic)),
                };
                out.push(value as u8);
                out.push((value >> 8) as u8);
            }
            Mode::Rel => {
                let target = match &line.raw {
                    RawOperand::Addr(v) => resolve(v, &line.mnemonic)?,
                    _ => return Err(bad_operands(&line.mnemonic)),
                };
                let offset = target as i32 - (pc as i32 + 2);
                if !(-128..=127).contains(&offset) {
                    return Err(bad_operands(&line.mnemonic));
                }
                out.push(offset as i8 as u8);
            }
        }
        pc = pc.wrapping_add(mode_size(line.mode) as u16);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(program: &[u8]) -> Mos6502 {
        let mut cpu = Mos6502::new();
        cpu.load_bytes(0x0200, program);
        cpu.set_pc(0x0200);
        cpu
    }

    #[test]
    fn adc_and_store() {
        // LDA #$05; STA $10; LDA #$03; ADC $10; STA $11; BRK
        let mut cpu = machine(&[
            0xA9, 0x05, 0x85, 0x10, 0xA9, 0x03, 0x65, 0x10, 0x85, 0x11, 0x00,
        ]);
        cpu.run(100);
        assert_eq!(cpu.read(0x11), 8);
        assert_eq!(cpu.a, 8);
        assert!(cpu.is_halted());
    }

    #[test]
    fn loop_sums_with_branch() {
        // LDX #$00; LDA #$00; loop: INX; CLC; ADC #$01... build sum 1..5 in A via zp $10 counter
        // LDA #$00; STA $10; LDX #$05; loop: TXA; CLC; ADC $10; STA $10; DEX; BNE loop; LDA $10; BRK
        let mut cpu = machine(&[
            0xA9, 0x00, 0x85, 0x10, 0xA2, 0x05, 0x8A, 0x18, 0x65, 0x10, 0x85, 0x10, 0xCA, 0xD0,
            0xF7, 0xA5, 0x10, 0x00,
        ]);
        cpu.run(1000);
        assert_eq!(cpu.a, 15);
        assert_eq!(cpu.read(0x10), 15);
    }

    #[test]
    fn jsr_rts_subroutine() {
        // JSR $0206; STA $10; BRK; (pad) LDA #$2A; RTS  -- layout: 0200 JSR 0207? compute below
        // 0200: 20 07 02 (JSR $0207) 0203: 85 10 (STA $10) 0205: 00 (BRK) 0206: EA (NOP pad) 0207: A9 2A 60
        let mut cpu = machine(&[0x20, 0x07, 0x02, 0x85, 0x10, 0x00, 0xEA, 0xA9, 0x2A, 0x60]);
        cpu.run(100);
        assert_eq!(cpu.read(0x10), 0x2A);
    }

    #[test]
    fn adc_overflow_and_carry_flags() {
        // LDA #$7F; CLC; ADC #$01; BRK -> V set, N set, C clear, A=0x80
        let mut cpu = machine(&[0xA9, 0x7F, 0x18, 0x69, 0x01, 0x00]);
        cpu.run(100);
        assert_eq!(cpu.a, 0x80);
        assert_ne!(cpu.status & FLAG_V, 0);
        assert_ne!(cpu.status & FLAG_N, 0);
        assert_eq!(cpu.status & FLAG_C, 0);
        // LDA #$FF; CLC; ADC #$01 -> A=0, C set, Z set
        let mut cpu = machine(&[0xA9, 0xFF, 0x18, 0x69, 0x01, 0x00]);
        cpu.run(100);
        assert_eq!(cpu.a, 0);
        assert_ne!(cpu.status & FLAG_C, 0);
        assert_ne!(cpu.status & FLAG_Z, 0);
    }

    #[test]
    fn sbc_borrow_and_shifts() {
        // SEC; LDA #$10; SBC #$01 -> 0x0F, C set; BRK
        let mut cpu = machine(&[0x38, 0xA9, 0x10, 0xE9, 0x01, 0x00]);
        cpu.run(100);
        assert_eq!(cpu.a, 0x0F);
        assert_ne!(cpu.status & FLAG_C, 0);
        // SEC; LDA #$10; SBC #$01; ASL A -> 0x1E (C clear); LSR A -> 0x0F (C clear); BRK
        let mut cpu = machine(&[0x38, 0xA9, 0x10, 0xE9, 0x01, 0x0A, 0x4A, 0x00]);
        cpu.run(100);
        assert_eq!(cpu.a, 0x0F);
        assert_eq!(cpu.status & FLAG_C, 0);
    }

    #[test]
    fn indexed_and_indirect_addressing() {
        // LDA #$2A; STA $0200? use abs: LDA #$77; STA $0300; LDX #$05; LDA $02FB,X; STA $10; BRK
        // 0200 A9 77 | 0202 8D 00 03 | 0205 A2 05 | 0207 BD FB 02 | 020A 85 10 | 020C 00
        let mut cpu = machine(&[
            0xA9, 0x77, 0x8D, 0x00, 0x03, 0xA2, 0x05, 0xBD, 0xFB, 0x02, 0x85, 0x10, 0x00,
        ]);
        cpu.run(100);
        assert_eq!(cpu.read(0x10), 0x77);
        // (zp),Y: store pointer $20/$21 = $0400, LDY #$03, LDA ($20),Y after STA $0403
        // LDA #$5A; STA $0403; LDA #$00; STA $20; LDA #$04; STA $21; LDY #$03; LDA ($20),Y; STA $11; BRK
        let mut cpu = machine(&[
            0xA9, 0x5A, 0x8D, 0x03, 0x04, 0xA9, 0x00, 0x85, 0x20, 0xA9, 0x04, 0x85, 0x21, 0xA0,
            0x03, 0xB1, 0x20, 0x85, 0x11, 0x00,
        ]);
        cpu.run(200);
        assert_eq!(cpu.read(0x11), 0x5A);
    }

    #[test]
    fn unknown_opcode_halts() {
        let mut cpu = machine(&[0x02]);
        assert!(!cpu.step());
        assert!(cpu.is_halted());
    }
}
