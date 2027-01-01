// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! CPU emulation boundary for the non-native targets.
//!
//! The native compiler emits genuine ARM32/AArch64 machine code; the
//! retained SOPHIE CPUs are reached only through emulation behind this
//! trait. This module provides the boundary plus MOS 6502, Z80, 8086
//! and classic ARM (ARMv1/v2/v3-era, 32-bit model) cores with matching
//! assembler subsets (6502 binary arithmetic only: decimal mode
//! executes as binary, matching the integer model elsewhere; 8086
//! segment physical addresses wrap into the 64 KiB flat memory; ARM
//! addresses likewise wrap at 16 bits and 26-bit legacy PC masking is
//! not modelled).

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

    pub fn stack_push(&mut self, value: u8) {
        self.push(value);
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

const Z_S: u8 = 0x80;
const Z_Z: u8 = 0x40;
const Z_H: u8 = 0x10;
const Z_PV: u8 = 0x08;
const Z_N: u8 = 0x04;
const Z_C: u8 = 0x01;

/// Zilog Z80 with 64 KiB of flat RAM.
/// Reset state: all registers 0, SP = 0xFFFF, PC = 0.
#[derive(Debug)]
pub struct Z80 {
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    pub sp: u16,
    pub pc: u16,
    f: u8,
    shadow_b: u8,
    shadow_c: u8,
    shadow_d: u8,
    shadow_e: u8,
    shadow_h: u8,
    shadow_l: u8,
    shadow_a: u8,
    shadow_f: u8,
    halted: bool,
    memory: alloc::vec::Vec<u8>,
}

impl Default for Z80 {
    fn default() -> Self {
        Self::new()
    }
}

impl Z80 {
    pub fn new() -> Self {
        Self {
            a: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            h: 0,
            l: 0,
            sp: 0xFFFF,
            pc: 0,
            f: 0,
            shadow_b: 0,
            shadow_c: 0,
            shadow_d: 0,
            shadow_e: 0,
            shadow_h: 0,
            shadow_l: 0,
            shadow_a: 0,
            shadow_f: 0,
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

    pub fn set_pc(&mut self, pc: u16) {
        self.pc = pc;
    }

    pub fn stack_push(&mut self, value: u8) {
        self.push8(value);
    }

    pub fn flags(&self) -> u8 {
        self.f
    }

    fn hl(&self) -> u16 {
        ((self.h as u16) << 8) | self.l as u16
    }

    fn set_hl(&mut self, value: u16) {
        self.h = (value >> 8) as u8;
        self.l = value as u8;
    }

    fn pair(&self, index: u8) -> u16 {
        match index {
            0 => ((self.b as u16) << 8) | self.c as u16,
            1 => ((self.d as u16) << 8) | self.e as u16,
            2 => self.hl(),
            _ => self.sp,
        }
    }

    fn set_pair(&mut self, index: u8, value: u16) {
        match index {
            0 => {
                self.b = (value >> 8) as u8;
                self.c = value as u8;
            }
            1 => {
                self.d = (value >> 8) as u8;
                self.e = value as u8;
            }
            2 => self.set_hl(value),
            _ => self.sp = value,
        }
    }

    fn get_reg(&self, index: u8) -> u8 {
        match index {
            0 => self.b,
            1 => self.c,
            2 => self.d,
            3 => self.e,
            4 => self.h,
            5 => self.l,
            6 => self.read(self.hl()),
            _ => self.a,
        }
    }

    fn set_reg(&mut self, index: u8, value: u8) {
        match index {
            0 => self.b = value,
            1 => self.c = value,
            2 => self.d = value,
            3 => self.e = value,
            4 => self.h = value,
            5 => self.l = value,
            6 => {
                let addr = self.hl();
                self.write(addr, value);
            }
            _ => self.a = value,
        }
    }

    fn flag(&self, mask: u8) -> bool {
        self.f & mask != 0
    }

    fn set_flag(&mut self, mask: u8, value: bool) {
        if value {
            self.f |= mask;
        } else {
            self.f &= !mask;
        }
    }

    fn set_sz(&mut self, value: u8) {
        self.set_flag(Z_S, value & 0x80 != 0);
        self.set_flag(Z_Z, value == 0);
    }

    fn set_szpv(&mut self, value: u8, pv: bool) {
        self.set_sz(value);
        self.set_flag(Z_PV, pv);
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

    fn push8(&mut self, value: u8) {
        self.sp = self.sp.wrapping_sub(1);
        self.write(self.sp, value);
    }

    fn pop8(&mut self) -> u8 {
        let value = self.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        value
    }

    fn push16(&mut self, value: u16) {
        self.push8((value >> 8) as u8);
        self.push8(value as u8);
    }

    fn pop16(&mut self) -> u16 {
        let lo = self.pop8() as u16;
        let hi = self.pop8() as u16;
        (hi << 8) | lo
    }

    fn alu(&mut self, op: u8, value: u8) {
        match op {
            0 => self.add_a(value, false),
            1 => self.add_a(value, true),
            2 => self.sub_a(value, false, true),
            3 => self.sub_a(value, true, true),
            4 => {
                self.a &= value;
                self.set_flag(Z_H, true);
                self.set_flag(Z_N, false);
                self.set_flag(Z_C, false);
                self.set_szpv(self.a, self.a.count_ones().is_multiple_of(2));
            }
            5 => {
                self.a ^= value;
                self.set_flag(Z_H, false);
                self.set_flag(Z_N, false);
                self.set_flag(Z_C, false);
                self.set_szpv(self.a, self.a.count_ones().is_multiple_of(2));
            }
            6 => {
                self.a |= value;
                self.set_flag(Z_H, false);
                self.set_flag(Z_N, false);
                self.set_flag(Z_C, false);
                self.set_szpv(self.a, self.a.count_ones().is_multiple_of(2));
            }
            _ => self.sub_a(value, false, false),
        }
    }

    fn add_a(&mut self, value: u8, with_carry: bool) {
        let carry = (with_carry && self.flag(Z_C)) as u16;
        let sum = self.a as u16 + value as u16 + carry;
        let result = sum as u8;
        self.set_flag(Z_C, sum > 0xFF);
        self.set_flag(
            Z_H,
            (self.a & 0xF) as u16 + (value & 0xF) as u16 + carry > 0xF,
        );
        self.set_flag(Z_N, false);
        self.set_flag(Z_PV, (!(self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.a = result;
        self.set_sz(self.a);
    }

    fn sub_a(&mut self, value: u8, with_carry: bool, store: bool) {
        let borrow = (with_carry && self.flag(Z_C)) as i16;
        let diff = self.a as i16 - value as i16 - borrow;
        let result = diff as u8;
        self.set_flag(Z_C, diff < 0);
        self.set_flag(
            Z_H,
            (self.a & 0xF) as i16 - (value & 0xF) as i16 - borrow < 0,
        );
        self.set_flag(Z_PV, ((self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.set_flag(Z_N, true);
        if store {
            self.a = result;
        }
        self.set_sz(result);
    }

    fn inc8(&mut self, value: u8) -> u8 {
        let result = value.wrapping_add(1);
        self.set_flag(Z_H, value & 0xF == 0xF);
        self.set_flag(Z_PV, value == 0x7F);
        self.set_flag(Z_N, false);
        self.set_sz(result);
        result
    }

    fn dec8(&mut self, value: u8) -> u8 {
        let result = value.wrapping_sub(1);
        self.set_flag(Z_H, value & 0xF == 0);
        self.set_flag(Z_PV, value == 0x80);
        self.set_flag(Z_N, true);
        self.set_sz(result);
        result
    }

    fn add_hl(&mut self, value: u16) {
        let hl = self.hl();
        let sum = hl as u32 + value as u32;
        self.set_flag(Z_C, sum > 0xFFFF);
        self.set_flag(Z_H, (hl & 0xFFF) as u32 + (value & 0xFFF) as u32 > 0xFFF);
        self.set_flag(Z_N, false);
        self.set_hl(sum as u16);
    }

    fn cond(&self, index: u8) -> bool {
        match index & 7 {
            0 => !self.flag(Z_Z),
            1 => self.flag(Z_Z),
            2 => !self.flag(Z_C),
            3 => self.flag(Z_C),
            4 => !self.flag(Z_PV),
            5 => self.flag(Z_PV),
            6 => !self.flag(Z_S),
            _ => self.flag(Z_S),
        }
    }

    fn execute_cb(&mut self, op: u8) {
        let reg = op & 7;
        let group = op >> 6;
        let bits = (op >> 3) & 7;
        match group {
            0 => {
                let value = self.get_reg(reg);
                let carry = self.flag(Z_C);
                let (result, new_carry) = match bits {
                    0 => (value.rotate_left(1), value & 0x80 != 0),
                    1 => (value.rotate_right(1), value & 0x01 != 0),
                    2 => ((value << 1) | carry as u8, value & 0x80 != 0),
                    3 => ((value >> 1) | ((carry as u8) << 7), value & 0x01 != 0),
                    4 => (value << 1, value & 0x80 != 0),
                    5 => (((value as i8) >> 1) as u8, value & 0x01 != 0),
                    _ => (value >> 1, value & 0x01 != 0),
                };
                if bits == 5 {
                    self.set_flag(Z_C, value & 0x80 != 0);
                } else {
                    self.set_flag(Z_C, new_carry);
                }
                self.set_flag(Z_H, false);
                self.set_flag(Z_N, false);
                self.set_reg(reg, result);
                self.set_szpv(result, result.count_ones().is_multiple_of(2));
            }
            1 => {
                let value = self.get_reg(reg);
                self.set_flag(Z_Z, value & (1 << bits) == 0);
                self.set_flag(Z_H, true);
                self.set_flag(Z_N, false);
                self.set_flag(Z_PV, value & (1 << bits) == 0);
            }
            2 => {
                let value = self.get_reg(reg) & !(1 << bits);
                self.set_reg(reg, value);
            }
            _ => {
                let value = self.get_reg(reg) | (1 << bits);
                self.set_reg(reg, value);
            }
        }
    }
}

impl Cpu for Z80 {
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
        let op = self.fetch();
        match op {
            0x00 => {}
            0x76 => {
                self.halted = true;
                return true;
            }
            0x40..=0x7F => {
                let dst = (op >> 3) & 7;
                let src = op & 7;
                let value = self.get_reg(src);
                self.set_reg(dst, value);
            }
            0x80..=0xBF => {
                let value = self.get_reg(op & 7);
                self.alu((op >> 3) & 7, value);
            }
            _ if op & 0xC7 == 0x04 => {
                let reg = (op >> 3) & 7;
                let value = self.inc8(self.get_reg(reg));
                self.set_reg(reg, value);
            }
            _ if op & 0xC7 == 0x05 => {
                let reg = (op >> 3) & 7;
                let value = self.dec8(self.get_reg(reg));
                self.set_reg(reg, value);
            }
            _ if op & 0xC7 == 0x06 => {
                let reg = (op >> 3) & 7;
                let value = self.fetch();
                self.set_reg(reg, value);
            }
            _ if op & 0xCF == 0x01 => {
                let value = self.fetch16();
                self.set_pair((op >> 4) & 3, value);
            }
            _ if op & 0xCF == 0x03 => {
                let index = (op >> 4) & 3;
                let value = self.pair(index).wrapping_add(1);
                self.set_pair(index, value);
            }
            _ if op & 0xCF == 0x0B => {
                let index = (op >> 4) & 3;
                let value = self.pair(index).wrapping_sub(1);
                self.set_pair(index, value);
            }
            _ if op & 0xCF == 0x09 => {
                let value = self.pair((op >> 4) & 3);
                self.add_hl(value);
            }
            0x02 => {
                let addr = ((self.b as u16) << 8) | self.c as u16;
                let value = self.a;
                self.write(addr, value);
            }
            0x12 => {
                let addr = ((self.d as u16) << 8) | self.e as u16;
                let value = self.a;
                self.write(addr, value);
            }
            0x0A => {
                let addr = ((self.b as u16) << 8) | self.c as u16;
                self.a = self.read(addr);
                self.set_sz(self.a);
            }
            0x1A => {
                let addr = ((self.d as u16) << 8) | self.e as u16;
                self.a = self.read(addr);
                self.set_sz(self.a);
            }
            0x32 => {
                let addr = self.fetch16();
                let value = self.a;
                self.write(addr, value);
            }
            0x3A => {
                let addr = self.fetch16();
                self.a = self.read(addr);
                self.set_sz(self.a);
            }
            0x22 => {
                let addr = self.fetch16();
                let value = self.hl();
                self.write(addr, value as u8);
                self.write(addr.wrapping_add(1), (value >> 8) as u8);
            }
            0x2A => {
                let addr = self.fetch16();
                let lo = self.read(addr) as u16;
                let hi = self.read(addr.wrapping_add(1)) as u16;
                self.set_hl(lo | (hi << 8));
            }
            0xEB => {
                core::mem::swap(&mut self.d, &mut self.h);
                core::mem::swap(&mut self.e, &mut self.l);
            }
            0xE3 => {
                let addr = self.sp;
                let lo = self.read(addr) as u16;
                let hi = self.read(addr.wrapping_add(1)) as u16;
                let current = self.hl();
                self.write(addr, current as u8);
                self.write(addr.wrapping_add(1), (current >> 8) as u8);
                self.set_hl(lo | (hi << 8));
            }
            0x08 => {
                core::mem::swap(&mut self.a, &mut self.shadow_a);
                core::mem::swap(&mut self.f, &mut self.shadow_f);
            }
            0xD9 => {
                core::mem::swap(&mut self.b, &mut self.shadow_b);
                core::mem::swap(&mut self.c, &mut self.shadow_c);
                core::mem::swap(&mut self.d, &mut self.shadow_d);
                core::mem::swap(&mut self.e, &mut self.shadow_e);
                core::mem::swap(&mut self.h, &mut self.shadow_h);
                core::mem::swap(&mut self.l, &mut self.shadow_l);
            }
            0xF9 => {
                let value = self.hl();
                self.sp = value;
            }
            0xE9 => {
                self.pc = self.hl();
            }
            0x18 => {
                let offset = self.fetch() as i8;
                self.pc = self.pc.wrapping_add(offset as u16);
            }
            _ if op & 0xE7 == 0x20 => {
                let offset = self.fetch() as i8;
                if self.cond((op >> 3) & 3) {
                    self.pc = self.pc.wrapping_add(offset as u16);
                }
            }
            0x10 => {
                let offset = self.fetch() as i8;
                self.b = self.b.wrapping_sub(1);
                if self.b != 0 {
                    self.pc = self.pc.wrapping_add(offset as u16);
                }
            }
            0xC3 => {
                let target = self.fetch16();
                self.pc = target;
            }
            _ if op & 0xE7 == 0xC2 => {
                let target = self.fetch16();
                if self.cond((op >> 3) & 7) {
                    self.pc = target;
                }
            }
            0xCD => {
                let target = self.fetch16();
                let ret = self.pc;
                self.push16(ret);
                self.pc = target;
            }
            _ if op & 0xE7 == 0xC4 => {
                let target = self.fetch16();
                if self.cond((op >> 3) & 7) {
                    let ret = self.pc;
                    self.push16(ret);
                    self.pc = target;
                }
            }
            0xC9 => {
                self.pc = self.pop16();
            }
            _ if op & 0xE7 == 0xC0 => {
                if self.cond((op >> 3) & 7) {
                    self.pc = self.pop16();
                }
            }
            _ if op & 0xCF == 0xC5 => {
                let index = (op >> 4) & 3;
                let value = if index == 3 {
                    ((self.a as u16) << 8) | self.f as u16
                } else {
                    self.pair(index)
                };
                self.push16(value);
            }
            _ if op & 0xCF == 0xC1 => {
                let index = (op >> 4) & 3;
                let value = self.pop16();
                if index == 3 {
                    self.a = (value >> 8) as u8;
                    self.f = value as u8;
                } else {
                    self.set_pair(index, value);
                }
            }
            _ if op & 0xC7 == 0xC7 => {
                let ret = self.pc;
                self.push16(ret);
                self.pc = (op & 0x38) as u16;
            }
            _ if op & 0xC7 == 0xC6 => {
                let value = self.fetch();
                self.alu((op >> 3) & 7, value);
            }
            0xCB => {
                let cb_op = self.fetch();
                self.execute_cb(cb_op);
            }
            0xED => {
                let ed_op = self.fetch();
                match ed_op & 0xCF {
                    0x4A => self.add_hl_carry(self.pair((ed_op >> 4) & 3), false),
                    0x42 => self.add_hl_carry(self.pair((ed_op >> 4) & 3), true),
                    _ => {
                        self.halted = true;
                        return false;
                    }
                }
            }
            _ => {
                self.halted = true;
                return false;
            }
        }
        true
    }
}

impl Z80 {
    fn add_hl_carry(&mut self, value: u16, subtract: bool) {
        let hl = self.hl();
        let carry_in = self.flag(Z_C);
        if subtract {
            let diff = hl as i32 - value as i32 - carry_in as i32;
            let result = diff as u16;
            self.set_flag(Z_C, diff < 0);
            self.set_flag(
                Z_H,
                (hl & 0xFFF) as i32 - (value & 0xFFF) as i32 - (carry_in as i32) < 0,
            );
            self.set_flag(Z_N, true);
            self.set_hl(result);
        } else {
            let sum = hl as u32 + value as u32 + carry_in as u32;
            self.set_flag(Z_C, sum > 0xFFFF);
            self.set_flag(
                Z_H,
                (hl & 0xFFF) as u32 + (value & 0xFFF) as u32 + carry_in as u32 > 0xFFF,
            );
            self.set_flag(Z_N, false);
            self.set_hl(sum as u16);
        }
        self.set_sz(self.hl() as u8);
        self.set_flag(Z_S, self.hl() & 0x8000 != 0);
        self.set_flag(Z_Z, self.hl() == 0);
    }
}

#[derive(Debug, Clone, PartialEq)]
enum ZOperand {
    Empty,
    Reg(u8),
    Pair(u8),
    ParenPair(u8),
    AfAlt,
    ParenHl,
    ParenSp,
    Imm8(u8),
    Imm16(u16),
    Addr(AddrVal),
    Label(alloc::string::String),
    Cond(u8),
    DeHl,
}

fn z_bad(mnemonic: &str) -> alloc::string::String {
    alloc::format!("bad operands for {mnemonic}")
}

fn z_split_operands(text: &str) -> alloc::vec::Vec<alloc::string::String> {
    let mut parts = alloc::vec::Vec::new();
    let mut depth = 0i32;
    let mut current = alloc::string::String::new();
    for ch in text.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(core::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() || !parts.is_empty() {
        parts.push(current);
    }
    parts
}

fn z_classify(token: &str) -> Option<ZOperand> {
    match token {
        "" => Some(ZOperand::Empty),
        "A" => Some(ZOperand::Reg(7)),
        "B" => Some(ZOperand::Reg(0)),
        "C" => Some(ZOperand::Reg(1)),
        "D" => Some(ZOperand::Reg(2)),
        "E" => Some(ZOperand::Reg(3)),
        "H" => Some(ZOperand::Reg(4)),
        "L" => Some(ZOperand::Reg(5)),
        "BC" => Some(ZOperand::Pair(0)),
        "DE" => Some(ZOperand::Pair(1)),
        "HL" => Some(ZOperand::Pair(2)),
        "SP" => Some(ZOperand::Pair(3)),
        "AF" => Some(ZOperand::Pair(3)),
        "AF'" => Some(ZOperand::AfAlt),
        "(HL)" => Some(ZOperand::ParenHl),
        "(BC)" => Some(ZOperand::ParenPair(0)),
        "(DE)" => Some(ZOperand::ParenPair(1)),
        "(SP)" => Some(ZOperand::ParenSp),
        "NZ" => Some(ZOperand::Cond(0)),
        "Z" => Some(ZOperand::Cond(1)),
        "NC" => Some(ZOperand::Cond(2)),
        "PO" => Some(ZOperand::Cond(4)),
        "PE" => Some(ZOperand::Cond(5)),
        "P" => Some(ZOperand::Cond(6)),
        "M" => Some(ZOperand::Cond(7)),
        "(DE,HL)" => Some(ZOperand::DeHl),
        _ => {
            if token.starts_with('(') && token.ends_with(')') && token.len() > 2 {
                let inner = &token[1..token.len() - 1];
                return match parse_operand_number(inner) {
                    Some(v) => Some(ZOperand::Addr(AddrVal::Num(v))),
                    None => classify_addr_val(inner).map(|v| match v {
                        AddrVal::Label(name) => ZOperand::Label(name),
                        AddrVal::Num(n) => ZOperand::Addr(AddrVal::Num(n)),
                    }),
                };
            }
            if let Some(n) = parse_operand_number(token) {
                return Some(if token.starts_with('$') && token.len() > 3 {
                    ZOperand::Imm16(n)
                } else if n <= 0xFF {
                    ZOperand::Imm8(n as u8)
                } else {
                    ZOperand::Imm16(n)
                });
            }
            classify_addr_val(token).map(|v| match v {
                AddrVal::Label(name) => ZOperand::Label(name),
                AddrVal::Num(n) => ZOperand::Addr(AddrVal::Num(n)),
            })
        }
    }
}

fn z_reg_index(operand: &ZOperand) -> Option<u8> {
    match operand {
        ZOperand::Reg(r) => Some(*r),
        ZOperand::ParenHl => Some(6),
        _ => None,
    }
}

fn z_encode(
    mnemonic: &str,
    operands: &[ZOperand],
    resolve: &dyn Fn(&AddrVal) -> Result<u16, alloc::string::String>,
    pc: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    let err = || z_bad(mnemonic);
    let imm8 = |operand: &ZOperand| -> Result<u8, alloc::string::String> {
        match operand {
            ZOperand::Imm8(v) => Ok(*v),
            _ => Err(err()),
        }
    };
    let addr16 = |operand: &ZOperand| -> Result<u16, alloc::string::String> {
        match operand {
            ZOperand::Imm16(v) => Ok(*v),
            ZOperand::Addr(v) => resolve(v),
            ZOperand::Label(name) => resolve(&AddrVal::Label(name.clone())),
            _ => Err(err()),
        }
    };
    let relative = |operand: &ZOperand| -> Result<u8, alloc::string::String> {
        let target = addr16(operand)?;
        let offset = target as i32 - (pc as i32 + 2);
        if !(-128..=127).contains(&offset) {
            return Err(err());
        }
        Ok(offset as i8 as u8)
    };
    let alu_base = |name: &str| match name {
        "ADD" => Some(0x80u8),
        "ADC" => Some(0x88),
        "SUB" => Some(0x90),
        "SBC" => Some(0x98),
        "AND" => Some(0xA0),
        "XOR" => Some(0xA8),
        "OR" => Some(0xB0),
        "CP" => Some(0xB8),
        _ => None,
    };
    let bytes: alloc::vec::Vec<u8> = match mnemonic {
        "NOP" if operands.is_empty() => alloc::vec![0x00],
        "HALT" if operands.is_empty() => alloc::vec![0x76],
        "EX" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (ZOperand::Pair(1), ZOperand::Pair(2)) => alloc::vec![0xEB],
            (ZOperand::ParenSp, ZOperand::Pair(2)) => alloc::vec![0xE3],
            (ZOperand::AfAlt, ZOperand::AfAlt) => alloc::vec![0x08],
            _ => return Err(err()),
        },
        "EXX" if operands.is_empty() => alloc::vec![0xD9],
        "LD" if operands.len() == 2
            && matches!(operands[0], ZOperand::Pair(3))
            && matches!(operands[1], ZOperand::Pair(2)) =>
        {
            alloc::vec![0xF9]
        }
        "LD" if operands.len() == 2 => {
            let dst = &operands[0];
            let src = &operands[1];
            match (dst, src) {
                (ZOperand::Reg(d), ZOperand::Reg(s)) => {
                    alloc::vec![0x40 | (d << 3) | s]
                }
                (ZOperand::Reg(d), ZOperand::ParenHl) => alloc::vec![0x46 | (d << 3)],
                (ZOperand::ParenHl, ZOperand::Reg(s)) => alloc::vec![0x70 | s],
                (ZOperand::Reg(d), ZOperand::Imm8(_)) => {
                    alloc::vec![0x06 | (d << 3), imm8(src)?]
                }
                (ZOperand::ParenHl, ZOperand::Imm8(_)) => {
                    alloc::vec![0x36, imm8(src)?]
                }
                (ZOperand::Reg(7), ZOperand::ParenPair(0)) => alloc::vec![0x0A],
                (ZOperand::Reg(7), ZOperand::ParenPair(1)) => alloc::vec![0x1A],
                (ZOperand::ParenPair(0), ZOperand::Reg(7)) => alloc::vec![0x02],
                (ZOperand::ParenPair(1), ZOperand::Reg(7)) => alloc::vec![0x12],
                (ZOperand::Reg(7), ZOperand::Addr(_)) => {
                    let a = addr16(src)?;
                    alloc::vec![0x3A, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Addr(_), ZOperand::Reg(7)) => {
                    let a = addr16(dst)?;
                    alloc::vec![0x32, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Reg(7), ZOperand::Label(name)) => {
                    let a = resolve(&AddrVal::Label(name.clone()))?;
                    alloc::vec![0x3A, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Label(name), ZOperand::Reg(7)) => {
                    let a = resolve(&AddrVal::Label(name.clone()))?;
                    alloc::vec![0x32, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Pair(2), ZOperand::Addr(_)) => {
                    let a = addr16(src)?;
                    alloc::vec![0x2A, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Addr(_), ZOperand::Pair(2)) => {
                    let a = addr16(dst)?;
                    alloc::vec![0x22, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Pair(2), ZOperand::Label(name)) => {
                    let a = resolve(&AddrVal::Label(name.clone()))?;
                    alloc::vec![0x2A, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Label(name), ZOperand::Pair(2)) => {
                    let a = resolve(&AddrVal::Label(name.clone()))?;
                    alloc::vec![0x22, a as u8, (a >> 8) as u8]
                }
                (ZOperand::Pair(p), ZOperand::Imm16(_))
                | (ZOperand::Pair(p), ZOperand::Imm8(_)) => {
                    let a = addr16(src).or_else(|_| src_imm16(src))?;
                    alloc::vec![0x01 | (p << 4), a as u8, (a >> 8) as u8]
                }
                _ => return Err(err()),
            }
        }
        "INC" | "DEC" if operands.len() == 1 => {
            let dec = mnemonic == "DEC";
            match &operands[0] {
                ZOperand::Reg(r) => alloc::vec![(if dec { 0x05 } else { 0x04 }) | (r << 3)],
                ZOperand::ParenHl => alloc::vec![if dec { 0x35 } else { 0x34 }],
                ZOperand::Pair(p) => alloc::vec![(if dec { 0x0B } else { 0x03 }) | (p << 4)],
                _ => return Err(err()),
            }
        }
        "ADD" if operands.len() == 2 && matches!(operands[0], ZOperand::Pair(2)) => {
            match &operands[1] {
                ZOperand::Pair(p) => alloc::vec![0x09 | (p << 4)],
                _ => return Err(err()),
            }
        }
        _ if alu_base(mnemonic).is_some() => {
            let base = alu_base(mnemonic).unwrap();
            let src = if operands.len() == 2 {
                if !matches!(operands[0], ZOperand::Reg(7)) {
                    return Err(err());
                }
                &operands[1]
            } else if operands.len() == 1 {
                &operands[0]
            } else {
                return Err(err());
            };
            match src {
                ZOperand::Reg(r) => alloc::vec![base | r],
                ZOperand::ParenHl => alloc::vec![base | 6],
                ZOperand::Imm8(_) => alloc::vec![base + 0x46, imm8(src)?],
                _ => return Err(err()),
            }
        }
        "JP" => match operands {
            [ZOperand::ParenHl] => alloc::vec![0xE9],
            [target] => {
                let a = addr16(target)?;
                alloc::vec![0xC3, a as u8, (a >> 8) as u8]
            }
            [ZOperand::Cond(c), target] => {
                let a = addr16(target)?;
                alloc::vec![0xC2 | (c << 3), a as u8, (a >> 8) as u8]
            }
            _ => return Err(err()),
        },
        "JR" => match operands {
            [target] => alloc::vec![0x18, relative(target)?],
            [ZOperand::Cond(c), target] if *c <= 3 => {
                alloc::vec![0x20 | (c << 3), relative(target)?]
            }
            _ => return Err(err()),
        },
        "DJNZ" if operands.len() == 1 => alloc::vec![0x10, relative(&operands[0])?],
        "CALL" => match operands {
            [target] => {
                let a = addr16(target)?;
                alloc::vec![0xCD, a as u8, (a >> 8) as u8]
            }
            [ZOperand::Cond(c), target] => {
                let a = addr16(target)?;
                alloc::vec![0xC4 | (c << 3), a as u8, (a >> 8) as u8]
            }
            _ => return Err(err()),
        },
        "RET" => match operands {
            [] => alloc::vec![0xC9],
            [ZOperand::Cond(c)] => alloc::vec![0xC0 | (c << 3)],
            _ => return Err(err()),
        },
        "PUSH" if operands.len() == 1 => match &operands[0] {
            ZOperand::Pair(p) => alloc::vec![0xC5 | (p << 4)],
            _ => return Err(err()),
        },
        "POP" if operands.len() == 1 => match &operands[0] {
            ZOperand::Pair(p) => alloc::vec![0xC1 | (p << 4)],
            _ => return Err(err()),
        },
        "RST" if operands.len() == 1 => {
            let vector = match &operands[0] {
                ZOperand::Imm8(v) => *v as u16,
                ZOperand::Imm16(v) => *v,
                other => addr16(other)?,
            };
            if vector > 0x38 || vector % 8 != 0 {
                return Err(err());
            }
            alloc::vec![0xC7 | vector as u8]
        }
        "RLC" | "RRC" | "RL" | "RR" | "SLA" | "SRA" | "SRL" if operands.len() == 1 => {
            let Some(reg) = z_reg_index(&operands[0]) else {
                return Err(err());
            };
            let sub = match mnemonic {
                "RLC" => 0,
                "RRC" => 1,
                "RL" => 2,
                "RR" => 3,
                "SLA" => 4,
                "SRA" => 5,
                _ => 7,
            };
            alloc::vec![0xCB, (sub << 3) | reg]
        }
        "BIT" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (ZOperand::Imm8(bit), src) => {
                let Some(reg) = z_reg_index(src) else {
                    return Err(err());
                };
                alloc::vec![0xCB, 0x40 | (bit << 3) | reg]
            }
            _ => return Err(err()),
        },
        "RES" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (ZOperand::Imm8(bit), src) => {
                let Some(reg) = z_reg_index(src) else {
                    return Err(err());
                };
                alloc::vec![0xCB, 0x80 | (bit << 3) | reg]
            }
            _ => return Err(err()),
        },
        "SET" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (ZOperand::Imm8(bit), src) => {
                let Some(reg) = z_reg_index(src) else {
                    return Err(err());
                };
                alloc::vec![0xCB, 0xC0 | (bit << 3) | reg]
            }
            _ => return Err(err()),
        },
        "CLC" if operands.is_empty() => alloc::vec![0x18],
        _ => {
            let simple: Option<u16> = match (mnemonic, operands) {
                ("SCF", []) => Some(0x37),
                ("CCF", []) => Some(0x3F),
                ("CPL", []) => Some(0x2F),
                ("NEG", []) => Some(0xED44),
                _ => None,
            };
            match simple {
                Some(op) if op <= 0xFF => alloc::vec![op as u8],
                Some(op) => alloc::vec![(op >> 8) as u8, op as u8],
                None => return Err(err()),
            }
        }
    };
    Ok(bytes)
}

fn src_imm16(operand: &ZOperand) -> Result<u16, alloc::string::String> {
    match operand {
        ZOperand::Imm16(v) => Ok(*v),
        ZOperand::Imm8(v) => Ok(*v as u16),
        _ => Err(alloc::string::String::new()),
    }
}

/// Assembles the supported Z80 subset (see `z_encode`) at `base`.
/// Pass 1 resolves lengths with dummy label addresses; pass 2 encodes.
pub fn assemble_z80(
    lines: &[alloc::string::String],
    base: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    struct Parsed {
        label: Option<String>,
        mnemonic: String,
        operands: Vec<ZOperand>,
    }

    let mut parsed: Vec<Parsed> = Vec::new();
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
            parsed.push(Parsed {
                label,
                mnemonic: String::new(),
                operands: Vec::new(),
            });
            continue;
        }
        // Whitespace was removed, so take the longest known mnemonic prefix
        // ("LD A,65" compacts to "LDA,65" but encodes as LD).
        const KNOWN: &[&str] = &[
            "DJNZ", "CALL", "PUSH", "JP", "JR", "LD", "INC", "DEC", "ADD", "ADC", "SUB", "SBC",
            "AND", "XOR", "EXX", "RLC", "RRC", "SLA", "SRA", "SRL", "BIT", "RES", "SET", "RST",
            "NOP", "HALT", "SCF", "CCF", "CPL", "NEG", "CLC", "SEC", "CLI", "SEI", "CLD", "SED",
            "CLV", "DAA", "RET", "POP", "EX", "CP", "OR", "RL", "RR",
        ];
        let (mnemonic, operand_text) = match KNOWN.iter().find(|k| rest.starts_with(**k)) {
            Some(known) => (known.to_string(), &rest[known.len()..]),
            None => {
                let end = rest
                    .find(|c: char| !c.is_ascii_alphabetic())
                    .unwrap_or(rest.len());
                if end == 0 {
                    return Err(format!("bad operands for {rest}"));
                }
                (rest[..end].to_string(), &rest[end..])
            }
        };
        let operand_text = operand_text.strip_prefix(',').unwrap_or(operand_text);
        let mut operands = Vec::new();
        if !operand_text.is_empty() {
            for part in z_split_operands(operand_text) {
                let classified = z_classify(&part).ok_or_else(|| z_bad(&mnemonic))?;
                operands.push(classified);
            }
        }
        // "C" classifies as register C; in JP/JR/CALL/RET it is the carry
        // condition instead.
        if matches!(mnemonic.as_str(), "JP" | "JR" | "CALL" | "RET")
            && operands.first() == Some(&ZOperand::Reg(1))
        {
            operands[0] = ZOperand::Cond(3);
        }
        parsed.push(Parsed {
            label,
            mnemonic,
            operands,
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
            // Dummy resolution to the current pc keeps relative-branch range
            // checks inert during the sizing pass.
            let dummy = |_: &AddrVal| Ok(pc);
            let encoded = z_encode(&line.mnemonic, &line.operands, &dummy, pc)?;
            pc = pc.wrapping_add(encoded.len() as u16);
        }
    }

    let resolve = |value: &AddrVal| -> Result<u16, alloc::string::String> {
        match value {
            AddrVal::Num(n) => Ok(*n),
            AddrVal::Label(name) => labels
                .get(name)
                .copied()
                .ok_or_else(|| format!("unknown label {name}")),
        }
    };
    let mut out: Vec<u8> = Vec::new();
    let mut pc = base;
    for line in &parsed {
        if line.mnemonic.is_empty() {
            continue;
        }
        let encoded = z_encode(&line.mnemonic, &line.operands, &resolve, pc)?;
        pc = pc.wrapping_add(encoded.len() as u16);
        out.extend_from_slice(&encoded);
    }
    Ok(out)
}

const F_CF: u16 = 0x0001;
const F_PF: u16 = 0x0004;
const F_AF: u16 = 0x0010;
const F_ZF: u16 = 0x0040;
const F_SF: u16 = 0x0080;
const F_IF: u16 = 0x0200;
const F_DF: u16 = 0x0400;
const F_OF: u16 = 0x0800;

/// Intel 8086 (real mode) with 64 KiB of flat RAM; segment physical
/// addresses wrap into the flat memory. Reset: all registers 0 except
/// SP = 0xFFFE, flags = IF|reserved, PC = 0.
#[derive(Debug)]
pub struct X86 {
    pub ax: u16,
    pub bx: u16,
    pub cx: u16,
    pub dx: u16,
    pub sp: u16,
    pub bp: u16,
    pub si: u16,
    pub di: u16,
    pub es: u16,
    pub cs: u16,
    pub ss: u16,
    pub ds: u16,
    pub ip: u16,
    flags: u16,
    halted: bool,
    memory: alloc::vec::Vec<u8>,
}

impl Default for X86 {
    fn default() -> Self {
        Self::new()
    }
}

impl X86 {
    pub fn new() -> Self {
        Self {
            ax: 0,
            bx: 0,
            cx: 0,
            dx: 0,
            sp: 0xFFFE,
            bp: 0,
            si: 0,
            di: 0,
            es: 0,
            cs: 0,
            ss: 0,
            ds: 0,
            ip: 0,
            flags: F_IF | 0x0002,
            halted: false,
            memory: alloc::vec![0; 64 * 1024],
        }
    }

    pub fn with_memory(memory: alloc::vec::Vec<u8>, pc: u16) -> Self {
        let mut cpu = Self::new();
        cpu.memory = memory;
        cpu.ip = pc;
        cpu
    }

    pub fn into_memory(self) -> alloc::vec::Vec<u8> {
        self.memory
    }

    pub fn set_pc(&mut self, pc: u16) {
        self.ip = pc;
    }

    pub fn stack_push(&mut self, value: u8) {
        self.sp = self.sp.wrapping_sub(1);
        self.write(self.sp, value);
    }

    pub fn flags(&self) -> u16 {
        self.flags
    }

    fn flag(&self, mask: u16) -> bool {
        self.flags & mask != 0
    }

    fn set_flag(&mut self, mask: u16, value: bool) {
        if value {
            self.flags |= mask;
        } else {
            self.flags &= !mask;
        }
    }

    fn phys(&self, seg: u16, offset: u16) -> usize {
        ((((seg as u32) << 4) + offset as u32) & 0xFFFF) as usize
    }

    fn get_r16(&self, index: u8) -> u16 {
        match index {
            0 => self.ax,
            1 => self.cx,
            2 => self.dx,
            3 => self.bx,
            4 => self.sp,
            5 => self.bp,
            6 => self.si,
            _ => self.di,
        }
    }

    fn set_r16(&mut self, index: u8, value: u16) {
        match index {
            0 => self.ax = value,
            1 => self.cx = value,
            2 => self.dx = value,
            3 => self.bx = value,
            4 => self.sp = value,
            5 => self.bp = value,
            6 => self.si = value,
            _ => self.di = value,
        }
    }

    fn get_r8(&self, index: u8) -> u8 {
        match index {
            0 => self.ax as u8,
            1 => self.cx as u8,
            2 => self.dx as u8,
            3 => self.bx as u8,
            4 => (self.ax >> 8) as u8,
            5 => (self.cx >> 8) as u8,
            6 => (self.dx >> 8) as u8,
            _ => (self.bx >> 8) as u8,
        }
    }

    fn set_r8(&mut self, index: u8, value: u8) {
        match index {
            0 => self.ax = (self.ax & 0xFF00) | value as u16,
            1 => self.cx = (self.cx & 0xFF00) | value as u16,
            2 => self.dx = (self.dx & 0xFF00) | value as u16,
            3 => self.bx = (self.bx & 0xFF00) | value as u16,
            4 => self.ax = (self.ax & 0x00FF) | ((value as u16) << 8),
            5 => self.cx = (self.cx & 0x00FF) | ((value as u16) << 8),
            6 => self.dx = (self.dx & 0x00FF) | ((value as u16) << 8),
            _ => self.bx = (self.bx & 0x00FF) | ((value as u16) << 8),
        }
    }

    fn seg_value(&self, index: u8) -> u16 {
        match index {
            0 => self.es,
            1 => self.cs,
            2 => self.ss,
            _ => self.ds,
        }
    }

    fn fetch(&mut self) -> u8 {
        let value = self.read(self.ip);
        self.ip = self.ip.wrapping_add(1);
        value
    }

    fn fetch16(&mut self) -> u16 {
        let lo = self.fetch() as u16;
        let hi = self.fetch() as u16;
        lo | (hi << 8)
    }

    fn push16(&mut self, value: u16) {
        self.stack_push((value >> 8) as u8);
        self.stack_push(value as u8);
    }

    fn pop16(&mut self) -> u16 {
        let lo = self.read(self.sp) as u16;
        self.sp = self.sp.wrapping_add(1);
        let hi = self.read(self.sp) as u16;
        self.sp = self.sp.wrapping_add(1);
        (hi << 8) | lo
    }

    fn set_szpf(&mut self, result: u16, size16: bool) {
        let (value, sign) = if size16 {
            (result, 0x8000u16)
        } else {
            (result & 0xFF, 0x80)
        };
        self.set_flag(F_SF, value & sign != 0);
        self.set_flag(F_ZF, value == 0);
        self.set_flag(F_PF, (value as u8).count_ones().is_multiple_of(2));
    }

    fn alu(&mut self, op: u8, lhs: u16, rhs: u16, size16: bool) -> u16 {
        // op: 0 ADD, 1 OR, 2 ADC, 3 SBB, 4 AND, 5 SUB, 6 XOR, 7 CMP
        let mask: u32 = if size16 { 0xFFFF } else { 0xFF };
        let sign_bit: u32 = if size16 { 0x8000 } else { 0x80 };
        let lhs = lhs as u32 & mask;
        let rhs = rhs as u32 & mask;
        match op {
            0 | 2 => {
                let carry = if op == 2 && self.flag(F_CF) { 1 } else { 0 };
                let sum = lhs + rhs + carry;
                self.set_flag(F_CF, sum > mask);
                self.set_flag(F_AF, (lhs & 0xF) + (rhs & 0xF) + carry > 0xF);
                self.set_flag(F_OF, ((lhs ^ sum) & (rhs ^ sum) & sign_bit) != 0);
                self.set_szpf((sum & mask) as u16, size16);
                (sum & mask) as u16
            }
            3 | 5 | 7 => {
                let borrow: u32 = if op == 3 && self.flag(F_CF) { 1 } else { 0 };
                let diff = lhs as i64 - rhs as i64 - borrow as i64;
                let result = (diff as u32) & mask;
                self.set_flag(F_CF, diff < 0);
                self.set_flag(F_AF, (lhs & 0xF) < (rhs & 0xF) + borrow);
                self.set_flag(F_OF, ((lhs ^ rhs) & (lhs ^ result) & sign_bit) != 0);
                self.set_szpf(result as u16, size16);
                result as u16
            }
            1 | 4 | 6 => {
                let result = match op {
                    1 => lhs | rhs,
                    4 => lhs & rhs,
                    _ => lhs ^ rhs,
                };
                self.set_flag(F_CF, false);
                self.set_flag(F_OF, false);
                self.set_flag(F_AF, op == 4);
                self.set_szpf(result as u16, size16);
                result as u16
            }
            _ => 0,
        }
    }

    fn shift_once(&mut self, op: u8, value: u16, size16: bool, count: u32) -> u16 {
        // op: 0 ROL, 1 ROR, 2 RCL, 3 RCR, 4 SHL, 5 SHR, 6 SAL(=SHL), 7 SAR
        let bits = if size16 { 16 } else { 8 };
        let mask: u32 = if size16 { 0xFFFF } else { 0xFF };
        let mut result = value as u32 & mask;
        for _ in 0..count {
            let carry = self.flag(F_CF);
            let new_carry = match op {
                0 => (result >> (bits - 1)) & 1 != 0,
                1 => result & 1 != 0,
                2 => (result >> (bits - 1)) & 1 != 0,
                3 => result & 1 != 0,
                _ => (result >> (bits - 1)) & 1 != 0,
            };
            result = match op {
                0 => ((result << 1) | (result >> (bits - 1))) & mask,
                1 => (result >> 1) | ((result & 1) << (bits - 1)),
                2 => ((result << 1) | carry as u32) & mask,
                3 => (result >> 1) | ((carry as u32) << (bits - 1)),
                4 | 6 => (result << 1) & mask,
                5 => result >> 1,
                _ => (((result & mask) as i64) << 1 >> 1) as u32 & mask,
            };
            if op == 7 {
                // SAR: arithmetic shift preserving the sign bit.
                let signed = if size16 {
                    result as u16 as i16 as i32
                } else {
                    result as u8 as i8 as i32
                };
                result = (signed >> 1) as u32 & mask;
            }
            self.set_flag(F_CF, new_carry);
        }
        if count == 1 {
            let msb = |v: u32| v & (1 << (bits - 1)) != 0;
            match op {
                0 | 2 => self.set_flag(F_OF, msb(result) != self.flag(F_CF)),
                1 | 3 => {
                    let second = result & (1 << (bits - 2)) != 0;
                    self.set_flag(F_OF, msb(result) != second);
                }
                4 | 6 => self.set_flag(F_OF, msb(result) != self.flag(F_CF)),
                7 => self.set_flag(F_OF, false),
                _ => {}
            }
        }
        if matches!(op, 4..=7) {
            self.set_szpf(result as u16, size16);
        }
        result as u16
    }
}

struct ModRM {
    reg: u8,
    is_mem: bool,
    target: u16,
    ea: u16,
}

impl X86 {
    fn decode_modrm(&mut self, seg_override: Option<u16>) -> ModRM {
        let byte = self.fetch();
        let md = byte >> 6;
        let reg = (byte >> 3) & 7;
        let rm = byte & 7;
        if md == 3 {
            return ModRM {
                reg,
                is_mem: false,
                target: rm as u16,
                ea: 0,
            };
        }
        let (mut ea, uses_bp) = match rm {
            0 => (self.bx.wrapping_add(self.si), false),
            1 => (self.bx.wrapping_add(self.di), false),
            2 => (self.bp.wrapping_add(self.si), true),
            3 => (self.bp.wrapping_add(self.di), true),
            4 => (self.si, false),
            5 => (self.di, false),
            6 => {
                if md == 0 {
                    (self.fetch16(), false)
                } else {
                    (self.bp, true)
                }
            }
            _ => (self.bx, false),
        };
        match md {
            1 => {
                let disp = self.fetch() as i8 as i16 as u16;
                ea = ea.wrapping_add(disp);
            }
            2 => {
                let disp = self.fetch16();
                ea = ea.wrapping_add(disp);
            }
            _ => {}
        }
        let seg = seg_override.unwrap_or(if uses_bp { self.ss } else { self.ds });
        ModRM {
            reg,
            is_mem: true,
            target: self.phys(seg, ea) as u16,
            ea,
        }
    }

    fn read_rm(&self, rm: &ModRM, size16: bool) -> u16 {
        if rm.is_mem {
            if size16 {
                let lo = self.read(rm.target) as u16;
                let hi = self.read(rm.target.wrapping_add(1)) as u16;
                lo | (hi << 8)
            } else {
                self.read(rm.target) as u16
            }
        } else if size16 {
            self.get_r16(rm.target as u8)
        } else {
            self.get_r8(rm.target as u8) as u16
        }
    }

    fn write_rm(&mut self, rm: &ModRM, size16: bool, value: u16) {
        if rm.is_mem {
            self.write(rm.target, value as u8);
            if size16 {
                self.write(rm.target.wrapping_add(1), (value >> 8) as u8);
            }
        } else if size16 {
            self.set_r16(rm.target as u8, value);
        } else {
            self.set_r8(rm.target as u8, value as u8);
        }
    }

    fn read_reg_field(&self, reg: u8, size16: bool) -> u16 {
        if size16 {
            self.get_r16(reg)
        } else {
            self.get_r8(reg) as u16
        }
    }

    fn write_reg_field(&mut self, reg: u8, size16: bool, value: u16) {
        if size16 {
            self.set_r16(reg, value);
        } else {
            self.set_r8(reg, value as u8);
        }
    }

    fn cond_jcc(&self, index: u8) -> bool {
        match index & 0xF {
            0x0 => self.flag(F_OF),
            0x1 => !self.flag(F_OF),
            0x2 => self.flag(F_CF),
            0x3 => !self.flag(F_CF),
            0x4 => self.flag(F_ZF),
            0x5 => !self.flag(F_ZF),
            0x6 => self.flag(F_CF) || self.flag(F_ZF),
            0x7 => !self.flag(F_CF) && !self.flag(F_ZF),
            0x8 => self.flag(F_SF),
            0x9 => !self.flag(F_SF),
            0xA => self.flag(F_PF),
            0xB => !self.flag(F_PF),
            0xC => self.flag(F_SF) != self.flag(F_OF),
            0xD => self.flag(F_SF) == self.flag(F_OF),
            0xE => self.flag(F_ZF) || (self.flag(F_SF) != self.flag(F_OF)),
            _ => !self.flag(F_ZF) && (self.flag(F_SF) == self.flag(F_OF)),
        }
    }

    fn string_single(&mut self, opcode: u8, seg_override: Option<u16>) {
        let size16 = opcode & 1 == 1;
        let step: u16 = if size16 { 2 } else { 1 };
        let delta: i16 = if self.flag(F_DF) {
            -(step as i16)
        } else {
            step as i16
        };
        let ds_seg = seg_override.unwrap_or(self.ds);
        let read_at = |cpu: &Self, seg: u16, offset: u16| -> u16 {
            let addr = cpu.phys(seg, offset);
            if size16 {
                (cpu.memory[addr] as u16) | ((cpu.memory[(addr + 1) & 0xFFFF] as u16) << 8)
            } else {
                cpu.memory[addr] as u16
            }
        };
        match opcode & 0xFE {
            0xA4 => {
                let value = read_at(self, ds_seg, self.si);
                let dst = self.phys(self.es, self.di);
                self.memory[dst] = value as u8;
                if size16 {
                    self.memory[(dst + 1) & 0xFFFF] = (value >> 8) as u8;
                }
                self.si = self.si.wrapping_add(delta as u16);
                self.di = self.di.wrapping_add(delta as u16);
            }
            0xA6 => {
                let left = read_at(self, ds_seg, self.si);
                let right = read_at(self, self.es, self.di);
                self.alu(7, left, right, size16);
                self.si = self.si.wrapping_add(delta as u16);
                self.di = self.di.wrapping_add(delta as u16);
            }
            0xAA => {
                let dst = self.phys(self.es, self.di);
                let value = if size16 {
                    self.ax
                } else {
                    self.ax as u8 as u16
                };
                self.memory[dst] = value as u8;
                if size16 {
                    self.memory[(dst + 1) & 0xFFFF] = (value >> 8) as u8;
                }
                self.di = self.di.wrapping_add(delta as u16);
            }
            0xAC => {
                let value = read_at(self, ds_seg, self.si);
                if size16 {
                    self.ax = value;
                } else {
                    self.set_r8(0, value as u8);
                }
                self.si = self.si.wrapping_add(delta as u16);
            }
            0xAE => {
                let acc = if size16 {
                    self.ax
                } else {
                    self.ax as u8 as u16
                };
                let right = read_at(self, self.es, self.di);
                self.alu(7, acc, right, size16);
                self.di = self.di.wrapping_add(delta as u16);
            }
            _ => {}
        }
    }
}

impl Cpu for X86 {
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
        let mut seg_override: Option<u16> = None;
        let mut rep: Option<u8> = None;
        let mut opcode = self.fetch();
        loop {
            match opcode {
                0x26 => seg_override = Some(self.es),
                0x2E => seg_override = Some(self.cs),
                0x36 => seg_override = Some(self.ss),
                0x3E => seg_override = Some(self.ds),
                0xF2 | 0xF3 => rep = Some(opcode),
                _ => break,
            }
            opcode = self.fetch();
        }
        self.execute(opcode, seg_override, rep)
    }
}

impl X86 {
    fn execute_f6_f7(&mut self, size16: bool, seg_override: Option<u16>) -> bool {
        let rm = self.decode_modrm(seg_override);
        match rm.reg {
            0 => {
                let imm = if size16 {
                    self.fetch16()
                } else {
                    self.fetch() as u16
                };
                let lhs = self.read_rm(&rm, size16);
                self.alu(4, lhs, imm, size16);
                true
            }
            2 => {
                let value = self.read_rm(&rm, size16);
                let mask = if size16 { 0xFFFF } else { 0xFF };
                self.write_rm(&rm, size16, (!value) & mask);
                true
            }
            3 => {
                let value = self.read_rm(&rm, size16);
                let result = self.alu(5, 0, value, size16);
                self.write_rm(&rm, size16, result);
                true
            }
            4 => {
                let src = self.read_rm(&rm, size16);
                if size16 {
                    let product = self.ax as u32 * src as u32;
                    self.ax = product as u16;
                    self.dx = (product >> 16) as u16;
                    let carry = self.dx != 0;
                    self.set_flag(F_CF, carry);
                    self.set_flag(F_OF, carry);
                } else {
                    let product = (self.ax as u8 as u16) * (src as u8 as u16);
                    self.ax = product;
                    let carry = (product >> 8) != 0;
                    self.set_flag(F_CF, carry);
                    self.set_flag(F_OF, carry);
                }
                true
            }
            5 => {
                let src = self.read_rm(&rm, size16);
                if size16 {
                    let product = self.ax as i16 as i32 * src as i16 as i32;
                    self.ax = product as u16;
                    self.dx = (product >> 16) as u16;
                    let overflow = product != product as i16 as i32;
                    self.set_flag(F_CF, overflow);
                    self.set_flag(F_OF, overflow);
                } else {
                    let product = self.ax as u8 as i8 as i16 * src as u8 as i8 as i16;
                    self.ax = product as u16;
                    let overflow = product != product as i8 as i16;
                    self.set_flag(F_CF, overflow);
                    self.set_flag(F_OF, overflow);
                }
                true
            }
            6 => {
                let src = self.read_rm(&rm, size16) as u32;
                if src == 0 {
                    self.halted = true;
                    return false;
                }
                if size16 {
                    let dividend = ((self.dx as u32) << 16) | self.ax as u32;
                    let quotient = dividend / src;
                    if quotient > 0xFFFF {
                        self.halted = true;
                        return false;
                    }
                    self.ax = quotient as u16;
                    self.dx = (dividend % src) as u16;
                } else {
                    let dividend = self.ax as u32;
                    let quotient = dividend / src;
                    if quotient > 0xFF {
                        self.halted = true;
                        return false;
                    }
                    self.set_r8(0, quotient as u8);
                    self.set_r8(4, (dividend % src) as u8);
                }
                true
            }
            7 => {
                let src = self.read_rm(&rm, size16);
                if size16 {
                    let divisor = src as i16 as i32;
                    if divisor == 0 {
                        self.halted = true;
                        return false;
                    }
                    let dividend = (((self.dx as u32) << 16) | self.ax as u32) as i32;
                    let quotient = dividend.checked_div(divisor);
                    let remainder = dividend.checked_rem(divisor);
                    match (quotient, remainder) {
                        (Some(q), Some(r)) if q >= i16::MIN as i32 && q <= i16::MAX as i32 => {
                            self.ax = q as u16;
                            self.dx = r as u16;
                        }
                        _ => {
                            self.halted = true;
                            return false;
                        }
                    }
                } else {
                    let divisor = src as u8 as i8 as i16;
                    if divisor == 0 {
                        self.halted = true;
                        return false;
                    }
                    let dividend = self.ax as i16;
                    let quotient = dividend.checked_div(divisor);
                    let remainder = dividend.checked_rem(divisor);
                    match (quotient, remainder) {
                        (Some(q), Some(r)) if q >= i8::MIN as i16 && q <= i8::MAX as i16 => {
                            self.set_r8(0, q as u8);
                            self.set_r8(4, r as u8);
                        }
                        _ => {
                            self.halted = true;
                            return false;
                        }
                    }
                }
                true
            }
            _ => {
                self.halted = true;
                false
            }
        }
    }

    fn execute_fe_ff(&mut self, size16: bool, seg_override: Option<u16>) -> bool {
        let rm = self.decode_modrm(seg_override);
        match rm.reg {
            0 => {
                let old = self.read_rm(&rm, size16);
                let result = self.inc_dec_flags(old, size16, true);
                self.write_rm(&rm, size16, result);
                true
            }
            1 => {
                let old = self.read_rm(&rm, size16);
                let result = self.inc_dec_flags(old, size16, false);
                self.write_rm(&rm, size16, result);
                true
            }
            2 if size16 => {
                let target = self.read_rm(&rm, true);
                let ret = self.ip;
                self.push16(ret);
                self.ip = target;
                true
            }
            3 if size16 => {
                if !rm.is_mem {
                    self.halted = true;
                    return false;
                }
                let off = self.read_rm(&rm, true);
                let seg = self.read_rm(
                    &ModRM {
                        reg: rm.reg,
                        is_mem: true,
                        target: rm.target.wrapping_add(2),
                        ea: rm.ea.wrapping_add(2),
                    },
                    true,
                );
                let ret = self.ip;
                let old_cs = self.cs;
                self.push16(old_cs);
                self.push16(ret);
                self.cs = seg;
                self.ip = off;
                true
            }
            4 if size16 => {
                self.ip = self.read_rm(&rm, true);
                true
            }
            5 if size16 => {
                if !rm.is_mem {
                    self.halted = true;
                    return false;
                }
                let off = self.read_rm(&rm, true);
                let seg = self.read_rm(
                    &ModRM {
                        reg: rm.reg,
                        is_mem: true,
                        target: rm.target.wrapping_add(2),
                        ea: rm.ea.wrapping_add(2),
                    },
                    true,
                );
                self.ip = off;
                self.cs = seg;
                true
            }
            6 if size16 => {
                let value = self.read_rm(&rm, true);
                self.push16(value);
                true
            }
            _ => {
                self.halted = true;
                false
            }
        }
    }

    fn inc_dec_flags(&mut self, old: u16, size16: bool, increment: bool) -> u16 {
        let mask: u16 = if size16 { 0xFFFF } else { 0xFF };
        let half: u16 = if size16 { 0x7FFF } else { 0x7F };
        let sign_min: u16 = if size16 { 0x8000 } else { 0x80 };
        let value = old & mask;
        let result = if increment {
            value.wrapping_add(1) & mask
        } else {
            value.wrapping_sub(1) & mask
        };
        if increment {
            self.set_flag(F_AF, value & 0xF == 0xF);
            self.set_flag(F_OF, value == half);
        } else {
            self.set_flag(F_AF, value & 0xF == 0);
            self.set_flag(F_OF, value == sign_min);
        }
        self.set_szpf(result, size16);
        result
    }

    fn string_op(&mut self, opcode: u8, seg_override: Option<u16>, rep: Option<u8>) {
        let is_compare = matches!(opcode, 0xA6 | 0xA7 | 0xAE | 0xAF);
        loop {
            self.string_single(opcode, seg_override);
            let Some(prefix) = rep else { break };
            self.cx = self.cx.wrapping_sub(1);
            if self.cx == 0 {
                break;
            }
            if is_compare {
                let zf = self.flag(F_ZF);
                if prefix == 0xF3 && !zf {
                    break;
                }
                if prefix == 0xF2 && zf {
                    break;
                }
            }
        }
    }

    fn execute(&mut self, opcode: u8, seg_override: Option<u16>, rep: Option<u8>) -> bool {
        match opcode {
            0x00..=0x3F if opcode & 0x07 <= 0x05 => {
                let alu_op = (opcode >> 3) & 7;
                let size16 = opcode & 1 == 1;
                if opcode & 0x07 == 0x04 {
                    let imm = self.fetch() as u16;
                    let result = self.alu(alu_op, self.ax as u8 as u16, imm, false);
                    if alu_op != 7 {
                        self.set_r8(0, result as u8);
                    }
                } else if opcode & 0x07 == 0x05 {
                    let imm = self.fetch16();
                    let result = self.alu(alu_op, self.ax, imm, true);
                    if alu_op != 7 {
                        self.ax = result;
                    }
                } else {
                    let rm = self.decode_modrm(seg_override);
                    let direction = opcode & 0x02 != 0;
                    let (dst_reg, src_value) = if direction {
                        (Some(rm.reg), self.read_rm(&rm, size16))
                    } else {
                        (None, self.read_reg_field(rm.reg, size16))
                    };
                    let lhs = match dst_reg {
                        Some(reg) => self.read_reg_field(reg, size16),
                        None => self.read_rm(&rm, size16),
                    };
                    let result = self.alu(alu_op, lhs, src_value, size16);
                    if alu_op != 7 {
                        match dst_reg {
                            Some(reg) => self.write_reg_field(reg, size16, result),
                            None => self.write_rm(&rm, size16, result),
                        }
                    }
                }
                true
            }
            0x40..=0x47 => {
                let index = opcode & 7;
                let old = self.get_r16(index);
                let result = self.inc_dec_flags(old, true, true);
                self.set_r16(index, result);
                true
            }
            0x48..=0x4F => {
                let index = opcode & 7;
                let old = self.get_r16(index);
                let result = self.inc_dec_flags(old, true, false);
                self.set_r16(index, result);
                true
            }
            0x50..=0x57 => {
                let value = self.get_r16(opcode & 7);
                self.push16(value);
                true
            }
            0x58..=0x5F => {
                let value = self.pop16();
                self.set_r16(opcode & 7, value);
                true
            }
            0xB0..=0xB7 => {
                let value = self.fetch();
                self.set_r8(opcode & 7, value);
                true
            }
            0xB8..=0xBF => {
                let value = self.fetch16();
                self.set_r16(opcode & 7, value);
                true
            }
            0x70..=0x7F => {
                let offset = self.fetch() as i8;
                if self.cond_jcc(opcode & 0xF) {
                    self.ip = self.ip.wrapping_add(offset as u16);
                }
                true
            }
            0x90 => true,
            0x91..=0x97 => {
                let other = self.get_r16(opcode & 7);
                self.set_r16(opcode & 7, self.ax);
                self.ax = other;
                true
            }
            0x98 => {
                self.ax = (self.ax as u8 as i8) as i16 as u16;
                true
            }
            0x99 => {
                self.dx = if self.ax & 0x8000 != 0 { 0xFFFF } else { 0 };
                true
            }
            0x9B => true,
            0x9C => {
                let flags = self.flags | 0x0002;
                self.push16(flags);
                true
            }
            0x9D => {
                let flags = self.pop16();
                self.flags = (flags & 0x0FFF) | 0x0002;
                true
            }
            0x9E => {
                self.set_r8(4, self.flags as u8);
                true
            }
            0x9F => {
                self.flags = (self.flags & 0xFF00) | (self.get_r8(4) as u16) | 0x0002;
                true
            }
            0xF8 => {
                self.set_flag(F_CF, false);
                true
            }
            0xF9 => {
                self.set_flag(F_CF, true);
                true
            }
            0xFA => {
                self.set_flag(F_IF, false);
                true
            }
            0xFB => {
                self.set_flag(F_IF, true);
                true
            }
            0xFC => {
                self.set_flag(F_DF, false);
                true
            }
            0xFD => {
                self.set_flag(F_DF, true);
                true
            }
            0xF5 => {
                self.set_flag(F_CF, !self.flag(F_CF));
                true
            }
            0xF4 | 0xCC => {
                self.halted = true;
                false
            }
            0xCE => {
                if self.flag(F_OF) {
                    self.halted = true;
                    return false;
                }
                true
            }
            0xCD => {
                let _interrupt = self.fetch();
                self.halted = true;
                false
            }
            0xCF => {
                self.ip = self.pop16();
                self.cs = self.pop16();
                self.flags = (self.pop16() & 0x0FFF) | 0x0002;
                true
            }
            0xC3 => {
                self.ip = self.pop16();
                true
            }
            0xC2 => {
                let imm = self.fetch16();
                self.ip = self.pop16();
                self.sp = self.sp.wrapping_add(imm);
                true
            }
            0xCB => {
                self.ip = self.pop16();
                self.cs = self.pop16();
                true
            }
            0xCA => {
                let imm = self.fetch16();
                self.ip = self.pop16();
                self.cs = self.pop16();
                self.sp = self.sp.wrapping_add(imm);
                true
            }
            0xE8 => {
                let rel = self.fetch16() as i16;
                let ret = self.ip;
                self.push16(ret);
                self.ip = self.ip.wrapping_add(rel as u16);
                true
            }
            0xE9 => {
                let rel = self.fetch16() as i16;
                self.ip = self.ip.wrapping_add(rel as u16);
                true
            }
            0xEA => {
                let off = self.fetch16();
                let seg = self.fetch16();
                self.ip = off;
                self.cs = seg;
                true
            }
            0xEB => {
                let rel = self.fetch() as i8;
                self.ip = self.ip.wrapping_add(rel as u16);
                true
            }
            0xE0..=0xE3 => {
                let offset = self.fetch() as i8;
                let taken = match opcode {
                    0xE3 => self.cx == 0,
                    _ => {
                        self.cx = self.cx.wrapping_sub(1);
                        if self.cx == 0 {
                            false
                        } else {
                            match opcode {
                                0xE2 => true,
                                0xE1 => !self.flag(F_ZF),
                                _ => self.flag(F_ZF),
                            }
                        }
                    }
                };
                if taken {
                    self.ip = self.ip.wrapping_add(offset as u16);
                }
                true
            }
            0xD7 => {
                let seg = seg_override.unwrap_or(self.ds);
                let addr = self.phys(seg, self.bx.wrapping_add(self.ax as u8 as u16));
                let value = self.memory[addr];
                self.set_r8(0, value);
                true
            }
            0xA4 | 0xA5 | 0xA6 | 0xA7 | 0xAA | 0xAB | 0xAC | 0xAD | 0xAE | 0xAF => {
                self.string_op(opcode, seg_override, rep);
                true
            }
            0xA8 | 0xA9 => {
                let size16 = opcode == 0xA9;
                let imm = if size16 {
                    self.fetch16()
                } else {
                    self.fetch() as u16
                };
                let lhs = if size16 {
                    self.ax
                } else {
                    self.ax as u8 as u16
                };
                self.alu(4, lhs, imm, size16);
                true
            }
            0x88..=0x8B => {
                let size16 = opcode & 1 == 1;
                let rm = self.decode_modrm(seg_override);
                if opcode & 2 == 0 {
                    let value = self.read_reg_field(rm.reg, size16);
                    self.write_rm(&rm, size16, value);
                } else {
                    let value = self.read_rm(&rm, size16);
                    self.write_reg_field(rm.reg, size16, value);
                }
                true
            }
            0x8C => {
                let rm = self.decode_modrm(seg_override);
                if rm.reg > 3 {
                    self.halted = true;
                    return false;
                }
                let value = self.seg_value(rm.reg);
                self.write_rm(&rm, true, value);
                true
            }
            0x8E => {
                let rm = self.decode_modrm(seg_override);
                if rm.reg > 3 {
                    self.halted = true;
                    return false;
                }
                let value = self.read_rm(&rm, true);
                match rm.reg {
                    0 => self.es = value,
                    1 => self.cs = value,
                    2 => self.ss = value,
                    _ => self.ds = value,
                }
                true
            }
            0x8D => {
                let rm = self.decode_modrm(seg_override);
                if !rm.is_mem {
                    self.halted = true;
                    return false;
                }
                self.write_reg_field(rm.reg, true, rm.ea);
                true
            }
            0xC6 | 0xC7 => {
                let size16 = opcode == 0xC7;
                let rm = self.decode_modrm(seg_override);
                if rm.reg != 0 {
                    self.halted = true;
                    return false;
                }
                let imm = if size16 {
                    self.fetch16()
                } else {
                    self.fetch() as u16
                };
                self.write_rm(&rm, size16, imm);
                true
            }
            0x84 | 0x85 => {
                let size16 = opcode == 0x85;
                let rm = self.decode_modrm(seg_override);
                let lhs = self.read_rm(&rm, size16);
                let rhs = self.read_reg_field(rm.reg, size16);
                self.alu(4, lhs, rhs, size16);
                true
            }
            0x86 | 0x87 => {
                let size16 = opcode == 0x87;
                let rm = self.decode_modrm(seg_override);
                let reg_value = self.read_reg_field(rm.reg, size16);
                let rm_value = self.read_rm(&rm, size16);
                self.write_rm(&rm, size16, reg_value);
                self.write_reg_field(rm.reg, size16, rm_value);
                true
            }
            0x80..=0x83 => {
                let size16 = opcode == 0x81 || opcode == 0x83;
                let rm = self.decode_modrm(seg_override);
                let imm = match opcode {
                    0x83 => self.fetch() as i8 as i16 as u16,
                    0x81 => self.fetch16(),
                    _ => self.fetch() as u16,
                };
                let lhs = self.read_rm(&rm, size16);
                let result = self.alu(rm.reg, lhs, imm, size16);
                if rm.reg != 7 {
                    self.write_rm(&rm, size16, result);
                }
                true
            }
            0xC4 | 0xC5 => {
                let rm = self.decode_modrm(seg_override);
                if !rm.is_mem {
                    self.halted = true;
                    return false;
                }
                let lo = self.read(rm.target) as u16;
                let hi = self.read(rm.target.wrapping_add(1)) as u16;
                let off = lo | (hi << 8);
                let lo2 = self.read(rm.target.wrapping_add(2)) as u16;
                let hi2 = self.read(rm.target.wrapping_add(3)) as u16;
                let seg = lo2 | (hi2 << 8);
                self.set_r16(rm.reg, off);
                if opcode == 0xC4 {
                    self.es = seg;
                } else {
                    self.ds = seg;
                }
                true
            }
            0xD0..=0xD3 => {
                let size16 = opcode & 1 == 1;
                let rm = self.decode_modrm(seg_override);
                let count_from_cl = opcode >= 0xD2;
                let count = if count_from_cl {
                    (self.cx & 0xFF) as u32
                } else {
                    1
                };
                if count == 0 {
                    return true;
                }
                let value = self.read_rm(&rm, size16);
                let result = self.shift_once(rm.reg, value, size16, count);
                self.write_rm(&rm, size16, result);
                true
            }
            0xF6 | 0xF7 => self.execute_f6_f7(opcode == 0xF7, seg_override),
            0xFE | 0xFF => self.execute_fe_ff(opcode == 0xFF, seg_override),
            _ => {
                self.halted = true;
                false
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum XDisp {
    Num(i32),
    Label(alloc::string::String, i32),
}

#[derive(Debug, Clone, PartialEq)]
struct XMem {
    rm: u8,
    has_base: bool,
    disp: XDisp,
    seg: Option<u8>,
    byte_size: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
enum XOp {
    R16(u8),
    R8(u8),
    Seg(u8),
    Imm(u32),
    Mem(XMem),
    Label(alloc::string::String),
}

fn x_bad(mnemonic: &str) -> alloc::string::String {
    alloc::format!("bad operands for {mnemonic}")
}

fn x_parse_mem(inner: &str, seg: Option<u8>, byte_size: Option<bool>) -> Option<XOp> {
    let mut regs: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    let mut label: Option<alloc::string::String> = None;
    let mut offset: i32 = 0;
    for term in inner.split('+') {
        if term.is_empty() {
            return None;
        }
        match term {
            "BX" => regs.push(7),
            "BP" => regs.push(6),
            "SI" => regs.push(4),
            "DI" => regs.push(5),
            _ => {
                let (sign, digits) = if let Some(rest) = term.strip_prefix('-') {
                    (-1i32, rest)
                } else {
                    (1i32, term)
                };
                if let Some(n) = parse_operand_number(digits) {
                    offset += sign * n as i32;
                } else if sign == 1 && classify_addr_val(term).is_some() {
                    match classify_addr_val(term) {
                        Some(AddrVal::Label(name)) if label.is_none() => label = Some(name),
                        _ => return None,
                    }
                } else {
                    return None;
                }
            }
        }
    }
    regs.sort_unstable();
    let rm = match regs.as_slice() {
        [] => 6,
        [7] => 7,
        [4] => 4,
        [5] => 5,
        [6] => 6,
        [4, 7] => 0,
        [5, 7] => 1,
        [4, 6] => 2,
        [5, 6] => 3,
        _ => return None,
    };
    let disp = match label {
        Some(name) => XDisp::Label(name, offset),
        None => XDisp::Num(offset),
    };
    Some(XOp::Mem(XMem {
        rm,
        has_base: !regs.is_empty(),
        disp,
        seg,
        byte_size,
    }))
}

fn x_classify(token: &str) -> Option<XOp> {
    let (byte_size, token) = if let Some(rest) = token.strip_prefix("BYTEPTR") {
        (Some(false), rest)
    } else if let Some(rest) = token.strip_prefix("WORDPTR") {
        (Some(true), rest)
    } else {
        (None, token)
    };
    let seg_names = ["ES", "CS", "SS", "DS"];
    if let Some(colon) = token.find(':') {
        let (seg_name, rest) = token.split_at(colon);
        if let Some(seg_index) = seg_names.iter().position(|name| *name == seg_name) {
            if rest.starts_with(":[") && rest.ends_with(']') {
                return x_parse_mem(&rest[2..rest.len() - 1], Some(seg_index as u8), byte_size);
            }
            return None;
        }
    }
    if token.starts_with('[') && token.ends_with(']') {
        return x_parse_mem(&token[1..token.len() - 1], None, byte_size);
    }
    let op = match token {
        "AX" => XOp::R16(0),
        "CX" => XOp::R16(1),
        "DX" => XOp::R16(2),
        "BX" => XOp::R16(3),
        "SP" => XOp::R16(4),
        "BP" => XOp::R16(5),
        "SI" => XOp::R16(6),
        "DI" => XOp::R16(7),
        "AL" => XOp::R8(0),
        "CL" => XOp::R8(1),
        "DL" => XOp::R8(2),
        "BL" => XOp::R8(3),
        "AH" => XOp::R8(4),
        "CH" => XOp::R8(5),
        "DH" => XOp::R8(6),
        "BH" => XOp::R8(7),
        "ES" => XOp::Seg(0),
        "CS" => XOp::Seg(1),
        "SS" => XOp::Seg(2),
        "DS" => XOp::Seg(3),
        _ => {
            if let Some(neg) = token.strip_prefix('-') {
                let v = parse_operand_number(neg)?;
                return Some(XOp::Imm(0u32.wrapping_sub(v as u32)));
            }
            if let Some(v) = parse_operand_number(token) {
                return Some(XOp::Imm(v as u32));
            }
            match classify_addr_val(token) {
                Some(AddrVal::Label(name)) => XOp::Label(name),
                _ => return None,
            }
        }
    };
    Some(op)
}

fn x_resolve_disp(
    disp: &XDisp,
    resolve: &dyn Fn(&AddrVal) -> Result<u16, alloc::string::String>,
) -> Result<i32, alloc::string::String> {
    match disp {
        XDisp::Num(n) => Ok(*n),
        XDisp::Label(name, offset) => Ok(resolve(&AddrVal::Label(name.clone()))? as i32 + *offset),
    }
}

fn x_modrm(
    reg: u8,
    operand: &XOp,
    resolve: &dyn Fn(&AddrVal) -> Result<u16, alloc::string::String>,
) -> Result<(u8, alloc::vec::Vec<u8>, Option<u8>), alloc::string::String> {
    match operand {
        XOp::R16(r) => Ok((0xC0 | (reg << 3) | r, alloc::vec![], None)),
        XOp::R8(r) => Ok((0xC0 | (reg << 3) | r, alloc::vec![], None)),
        XOp::Mem(mem) => {
            let disp = x_resolve_disp(&mem.disp, resolve)?;
            let (md, bytes): (u8, alloc::vec::Vec<u8>) = if !mem.has_base {
                (0, alloc::vec![disp as u8, (disp >> 8) as u8])
            } else if disp == 0 && mem.rm != 6 {
                (0, alloc::vec![])
            } else if (-128..=127).contains(&disp) {
                (1, alloc::vec![disp as u8])
            } else {
                (2, alloc::vec![disp as u8, (disp >> 8) as u8])
            };
            let seg_prefix = mem.seg.map(|s| [0x26u8, 0x2E, 0x36, 0x3E][s as usize]);
            Ok(((md << 6) | (reg << 3) | mem.rm, bytes, seg_prefix))
        }
        _ => Err(alloc::string::String::new()),
    }
}

fn x_encode(
    mnemonic: &str,
    operands: &[XOp],
    resolve: &dyn Fn(&AddrVal) -> Result<u16, alloc::string::String>,
    pc: u16,
    rep_prefix: Option<u8>,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    let err = || x_bad(mnemonic);
    let mut out: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    if let Some(prefix) = rep_prefix {
        out.push(prefix);
    }
    let emit_modrm = |reg: u8, operand: &XOp| x_modrm(reg, operand, resolve);
    let resolve_op = |operand: &XOp| -> Result<u16, alloc::string::String> {
        match operand {
            XOp::Imm(v) => Ok(*v as u16),
            XOp::Label(name) => resolve(&AddrVal::Label(name.clone())),
            _ => Err(err()),
        }
    };
    let imm8 = |operand: &XOp| -> Result<u8, alloc::string::String> {
        match operand {
            XOp::Imm(v) if *v <= 0xFF => Ok(*v as u8),
            XOp::Label(name) => {
                let v = resolve(&AddrVal::Label(name.clone()))?;
                if v > 0xFF {
                    return Err(err());
                }
                Ok(v as u8)
            }
            _ => Err(err()),
        }
    };
    let mem_byte_hint = |operand: &XOp| -> Option<bool> {
        match operand {
            XOp::Mem(mem) => mem.byte_size,
            _ => None,
        }
    };
    let is_reg16_mem = |operand: &XOp| matches!(operand, XOp::R16(_) | XOp::Mem(_));
    let is_reg8_mem = |operand: &XOp| matches!(operand, XOp::R8(_) | XOp::Mem(_));

    match mnemonic {
        "NOP" if operands.is_empty() => out.push(0x90),
        "HLT" if operands.is_empty() => out.push(0xF4),
        "CLC" if operands.is_empty() => out.push(0xF8),
        "SEC" if operands.is_empty() => out.push(0xF9),
        "CLI" if operands.is_empty() => out.push(0xFA),
        "STI" if operands.is_empty() => out.push(0xFB),
        "CLD" if operands.is_empty() => out.push(0xFC),
        "STD" if operands.is_empty() => out.push(0xFD),
        "CBW" if operands.is_empty() => out.push(0x98),
        "CWD" if operands.is_empty() => out.push(0x99),
        "CMC" if operands.is_empty() => out.push(0xF5),
        "PUSHF" if operands.is_empty() => out.push(0x9C),
        "POPF" if operands.is_empty() => out.push(0x9D),
        "LAHF" if operands.is_empty() => out.push(0x9E),
        "SAHF" if operands.is_empty() => out.push(0x9F),
        "XLAT" if operands.is_empty() => out.push(0xD7),
        "MOVS" | "MOVSB" if operands.is_empty() => out.push(0xA4),
        "MOVSW" if operands.is_empty() => out.push(0xA5),
        "CMPS" | "CMPSB" if operands.is_empty() => out.push(0xA6),
        "CMPSW" if operands.is_empty() => out.push(0xA7),
        "STOS" | "STOSB" if operands.is_empty() => out.push(0xAA),
        "STOSW" if operands.is_empty() => out.push(0xAB),
        "LODS" | "LODSB" if operands.is_empty() => out.push(0xAC),
        "LODSW" if operands.is_empty() => out.push(0xAD),
        "SCAS" | "SCASB" if operands.is_empty() => out.push(0xAE),
        "SCASW" if operands.is_empty() => out.push(0xAF),
        "MOV" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (XOp::R16(r), XOp::Imm(_)) | (XOp::R16(r), XOp::Label(_)) => {
                out.push(0xB8 | r);
                let v = resolve_op(&operands[1])?;
                out.push(v as u8);
                out.push((v >> 8) as u8);
            }
            (XOp::R8(r), XOp::Imm(_)) | (XOp::R8(r), XOp::Label(_)) => {
                out.push(0xB0 | r);
                out.push(imm8(&operands[1])?);
            }
            (XOp::R16(_), XOp::R16(_)) => {
                if let XOp::R16(dst) = operands[0] {
                    if let XOp::R16(src) = operands[1] {
                        out.push(0x89);
                        {
                            let (byte, disp_bytes, seg_prefix) = emit_modrm(src, &XOp::R16(dst))?;
                            if let Some(prefix) = seg_prefix {
                                out.push(prefix);
                            }
                            out.push(byte);
                            out.extend_from_slice(&disp_bytes);
                        }
                    }
                }
            }
            (XOp::R8(_), XOp::R8(_)) => {
                if let XOp::R8(dst) = operands[0] {
                    if let XOp::R8(src) = operands[1] {
                        out.push(0x88);
                        {
                            let (byte, disp_bytes, seg_prefix) = emit_modrm(src, &XOp::R8(dst))?;
                            if let Some(prefix) = seg_prefix {
                                out.push(prefix);
                            }
                            out.push(byte);
                            out.extend_from_slice(&disp_bytes);
                        }
                    }
                }
            }
            (XOp::R16(dst), src) if is_reg16_mem(src) => {
                out.push(0x8B);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*dst, src)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (dst, XOp::R16(src)) if is_reg16_mem(dst) => {
                out.push(0x89);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*src, dst)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (XOp::R8(dst), src) if is_reg8_mem(src) => {
                out.push(0x8A);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*dst, src)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (dst, XOp::R8(src)) if is_reg8_mem(dst) => {
                out.push(0x88);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*src, dst)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (XOp::Mem(_mem), XOp::Imm(_)) | (XOp::Mem(_mem), XOp::Label(_)) => {
                let byte = mem_byte_hint(&operands[0]).unwrap_or(false);
                if byte {
                    out.push(0xC6);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(0, &operands[0])?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                    out.push(imm8(&operands[1])?);
                } else {
                    out.push(0xC7);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(0, &operands[0])?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                    let v = resolve_op(&operands[1])?;
                    out.push(v as u8);
                    out.push((v >> 8) as u8);
                }
            }
            (XOp::Seg(seg), src) if is_reg16_mem(src) => {
                out.push(0x8E);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*seg, src)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (dst, XOp::Seg(seg)) if is_reg16_mem(dst) => {
                out.push(0x8C);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*seg, dst)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            _ => return Err(err()),
        },
        "LEA" if operands.len() == 2 => {
            if let (XOp::R16(reg), XOp::Mem(_)) = (&operands[0], &operands[1]) {
                out.push(0x8D);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, &operands[1])?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            } else {
                return Err(err());
            }
        }
        "XCHG" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (XOp::R16(0), XOp::R16(r)) | (XOp::R16(r), XOp::R16(0)) => {
                out.push(0x90 | *r);
            }
            (XOp::R16(a), XOp::R16(b)) => {
                out.push(0x87);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*b, &XOp::R16(*a))?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (XOp::R8(a), XOp::R8(b)) => {
                out.push(0x86);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*b, &XOp::R8(*a))?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            _ => return Err(err()),
        },
        "PUSH" if operands.len() == 1 => match &operands[0] {
            XOp::R16(r) => out.push(0x50 | r),
            XOp::Seg(s) => out.push(0x06 | (s << 3)),
            other if is_reg16_mem(other) => {
                out.push(0xFF);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(6, other)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            _ => return Err(err()),
        },
        "POP" if operands.len() == 1 => match &operands[0] {
            XOp::R16(r) => out.push(0x58 | r),
            XOp::Seg(s) if *s != 1 => out.push(0x07 | (s << 3)),
            other if is_reg16_mem(other) => {
                out.push(0x8F);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(0, other)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            _ => return Err(err()),
        },
        "INC" | "DEC" if operands.len() == 1 => {
            let dec = mnemonic == "DEC";
            match &operands[0] {
                XOp::R16(r) => out.push((if dec { 0x48 } else { 0x40 }) | r),
                XOp::R8(r) => {
                    out.push(0xFE);
                    {
                        let (byte, disp_bytes, seg_prefix) =
                            emit_modrm(if dec { 1 } else { 0 }, &XOp::R8(*r))?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                XOp::Mem(_) => {
                    let byte = mem_byte_hint(&operands[0]).unwrap_or(false);
                    out.push(if byte { 0xFE } else { 0xFF });
                    {
                        let (byte, disp_bytes, seg_prefix) =
                            emit_modrm(if dec { 1 } else { 0 }, &operands[0])?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                _ => return Err(err()),
            }
        }
        "ADD" | "OR" | "ADC" | "SBB" | "AND" | "SUB" | "XOR" | "CMP" if operands.len() == 2 => {
            let alu_op: u8 = match mnemonic {
                "ADD" => 0,
                "OR" => 1,
                "ADC" => 2,
                "SBB" => 3,
                "AND" => 4,
                "SUB" => 5,
                "XOR" => 6,
                _ => 7,
            };
            let base = alu_op << 3;
            match (&operands[0], &operands[1]) {
                (XOp::R8(0), XOp::Imm(_)) | (XOp::R8(0), XOp::Label(_)) => {
                    out.push(base | 0x04);
                    out.push(imm8(&operands[1])?);
                }
                (XOp::R16(0), XOp::Imm(_)) | (XOp::R16(0), XOp::Label(_)) => {
                    out.push(base | 0x05);
                    let v = resolve_op(&operands[1])?;
                    out.push(v as u8);
                    out.push((v >> 8) as u8);
                }
                (XOp::R16(reg), src) if is_reg16_mem(src) => {
                    out.push(base | 0x03);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, src)?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                (dst, XOp::R16(reg)) if is_reg16_mem(dst) => {
                    out.push(base | 0x01);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, dst)?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                (XOp::R8(reg), src) if is_reg8_mem(src) => {
                    out.push(base | 0x02);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, src)?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                (dst, XOp::R8(reg)) if is_reg8_mem(dst) => {
                    out.push(base);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, dst)?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                }
                (dst, XOp::Imm(_)) | (dst, XOp::Label(_)) if is_reg16_mem(dst) => {
                    let value = resolve_op(&operands[1])? as i32;
                    let signed = value as i16 as i32;
                    if (-128..=127).contains(&signed) && value <= 0xFFFF {
                        out.push(0x83);
                        {
                            let (byte, disp_bytes, seg_prefix) = emit_modrm(alu_op, dst)?;
                            if let Some(prefix) = seg_prefix {
                                out.push(prefix);
                            }
                            out.push(byte);
                            out.extend_from_slice(&disp_bytes);
                        }
                        out.push(signed as u8);
                    } else {
                        out.push(0x81);
                        {
                            let (byte, disp_bytes, seg_prefix) = emit_modrm(alu_op, dst)?;
                            if let Some(prefix) = seg_prefix {
                                out.push(prefix);
                            }
                            out.push(byte);
                            out.extend_from_slice(&disp_bytes);
                        }
                        out.push(value as u8);
                        out.push((value >> 8) as u8);
                    }
                }
                (dst, XOp::Imm(_)) | (dst, XOp::Label(_)) if is_reg8_mem(dst) => {
                    out.push(0x80);
                    {
                        let (byte, disp_bytes, seg_prefix) = emit_modrm(alu_op, dst)?;
                        if let Some(prefix) = seg_prefix {
                            out.push(prefix);
                        }
                        out.push(byte);
                        out.extend_from_slice(&disp_bytes);
                    }
                    out.push(imm8(&operands[1])?);
                }
                _ => return Err(err()),
            }
        }
        "TEST" if operands.len() == 2 => match (&operands[0], &operands[1]) {
            (XOp::R16(reg), src) if is_reg16_mem(src) => {
                out.push(0x85);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, src)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (XOp::R8(reg), src) if is_reg8_mem(src) => {
                out.push(0x84);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(*reg, src)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            (dst, XOp::Imm(_)) => {
                let byte = matches!(dst, XOp::R8(_)) || mem_byte_hint(dst).unwrap_or(false);
                out.push(if byte { 0xF6 } else { 0xF7 });
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(0, dst)?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
                if byte {
                    out.push(imm8(&operands[1])?);
                } else {
                    let v = resolve_op(&operands[1])?;
                    out.push(v as u8);
                    out.push((v >> 8) as u8);
                }
            }
            _ => return Err(err()),
        },
        "MUL" | "IMUL" | "DIV" | "IDIV" | "NOT" | "NEG" if operands.len() == 1 => {
            let sub = match mnemonic {
                "NOT" => 2,
                "NEG" => 3,
                "MUL" => 4,
                "IMUL" => 5,
                "DIV" => 6,
                _ => 7,
            };
            let byte =
                matches!(operands[0], XOp::R8(_)) || mem_byte_hint(&operands[0]).unwrap_or(false);
            out.push(if byte { 0xF6 } else { 0xF7 });
            {
                let (byte, disp_bytes, seg_prefix) = emit_modrm(sub, &operands[0])?;
                if let Some(prefix) = seg_prefix {
                    out.push(prefix);
                }
                out.push(byte);
                out.extend_from_slice(&disp_bytes);
            }
        }
        "SHL" | "SAL" | "SHR" | "SAR" | "ROL" | "ROR" | "RCL" | "RCR"
            if operands.len() == 1 || operands.len() == 2 =>
        {
            let sub: u8 = match mnemonic {
                "ROL" => 0,
                "ROR" => 1,
                "RCL" => 2,
                "RCR" => 3,
                "SHL" | "SAL" => 4,
                "SHR" => 5,
                _ => 7,
            };
            let (target, by_cl) = if operands.len() == 1 {
                (&operands[0], false)
            } else {
                match &operands[1] {
                    XOp::Imm(1) => (&operands[0], false),
                    XOp::R8(1) => (&operands[0], true),
                    _ => return Err(err()),
                }
            };
            let byte = matches!(target, XOp::R8(_)) || mem_byte_hint(target).unwrap_or(false);
            let base_op = if byte {
                if by_cl {
                    0xD2
                } else {
                    0xD0
                }
            } else if by_cl {
                0xD3
            } else {
                0xD1
            };
            out.push(base_op);
            {
                let (byte, disp_bytes, seg_prefix) = emit_modrm(sub, target)?;
                if let Some(prefix) = seg_prefix {
                    out.push(prefix);
                }
                out.push(byte);
                out.extend_from_slice(&disp_bytes);
            }
        }
        "JMP" if operands.len() == 1 => match &operands[0] {
            XOp::Mem(_) => {
                out.push(0xFF);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(4, &operands[0])?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            target => {
                let addr = resolve_op(target)?;
                let offset = addr as i32 - (pc as i32 + 3);
                out.push(0xE9);
                out.push(offset as u8);
                out.push((offset >> 8) as u8);
            }
        },
        "CALL" if operands.len() == 1 => match &operands[0] {
            XOp::Mem(_) => {
                out.push(0xFF);
                {
                    let (byte, disp_bytes, seg_prefix) = emit_modrm(2, &operands[0])?;
                    if let Some(prefix) = seg_prefix {
                        out.push(prefix);
                    }
                    out.push(byte);
                    out.extend_from_slice(&disp_bytes);
                }
            }
            target => {
                let addr = resolve_op(target)?;
                let offset = addr as i32 - (pc as i32 + 3);
                out.push(0xE8);
                out.push(offset as u8);
                out.push((offset >> 8) as u8);
            }
        },
        "RET" => match operands {
            [] => out.push(0xC3),
            [XOp::Imm(v)] => {
                out.push(0xC2);
                out.push(*v as u8);
                out.push((*v >> 8) as u8);
            }
            _ => return Err(err()),
        },
        "RETF" => match operands {
            [] => out.push(0xCB),
            [XOp::Imm(v)] => {
                out.push(0xCA);
                out.push(*v as u8);
                out.push((*v >> 8) as u8);
            }
            _ => return Err(err()),
        },
        "INT" if operands.len() == 1 => {
            out.push(0xCD);
            out.push(imm8(&operands[0])?);
        }
        "INTO" if operands.is_empty() => out.push(0xCE),
        "LOOP" | "LOOPE" | "LOOPNE" | "JCXZ" if operands.len() == 1 => {
            let opcode = match mnemonic {
                "LOOP" => 0xE2,
                "LOOPE" => 0xE1,
                "LOOPNE" => 0xE0,
                _ => 0xE3,
            };
            let target = resolve_op(&operands[0])?;
            let offset = target as i32 - (pc as i32 + 2);
            if !(-128..=127).contains(&offset) {
                return Err(err());
            }
            out.push(opcode);
            out.push(offset as u8);
        }
        _ => {
            let cc_name = match mnemonic {
                "JO" => Some(0u8),
                "JNO" => Some(1),
                "JB" => Some(2),
                "JAE" => Some(3),
                "JE" | "JZ" => Some(4),
                "JNE" | "JNZ" => Some(5),
                "JBE" => Some(6),
                "JA" => Some(7),
                "JS" => Some(8),
                "JNS" => Some(9),
                "JP" => Some(10),
                "JNP" => Some(11),
                "JL" => Some(12),
                "JGE" => Some(13),
                "JLE" => Some(14),
                "JG" => Some(15),
                _ => None,
            };
            let Some(cc) = cc_name else {
                return Err(err());
            };
            if operands.len() != 1 {
                return Err(err());
            }
            let target = resolve_op(&operands[0])?;
            let offset = target as i32 - (pc as i32 + 2);
            if !(-128..=127).contains(&offset) {
                return Err(err());
            }
            out.push(0x70 | cc);
            out.push(offset as u8);
        }
    }
    Ok(out)
}

/// Assembles the supported 8086 subset (Intel syntax) at `base`.
/// Pass 1 sizes instructions with dummy label resolution to the current pc.
pub fn assemble_8086(
    lines: &[alloc::string::String],
    base: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    struct Parsed {
        label: Option<String>,
        mnemonic: String,
        operands: Vec<XOp>,
        rep_prefix: Option<u8>,
    }

    const KNOWN: &[&str] = &[
        "MOVSB", "MOVSW", "LODSB", "LODSW", "STOSB", "STOSW", "CMPSB", "CMPSW", "SCASB", "SCASW",
        "LOOPNE", "MOVS", "LODS", "STOS", "CMPS", "SCAS", "LOOP", "LOOPE", "JCXZ", "CALL", "PUSH",
        "MOV", "ADD", "ADC", "SUB", "SBB", "AND", "XOR", "CMP", "TEST", "INC", "DEC", "MUL",
        "IMUL", "DIV", "IDIV", "NEG", "NOT", "SHL", "SAL", "SHR", "SAR", "ROL", "ROR", "RCL",
        "RCR", "JMP", "RET", "RETF", "INT", "INTO", "LEA", "XCHG", "NOP", "HLT", "CLC", "SEC",
        "CLI", "STI", "CLD", "STD", "CBW", "CWD", "PUSHF", "POPF", "LAHF", "SAHF", "XLAT", "POP",
        "JE", "JNE", "JZ", "JNZ", "JS", "JNS", "JP", "JNP", "JO", "JNO", "JB", "JAE", "JBE", "JA",
        "JL", "JGE", "JLE", "JG", "CMC", "REPNE", "REPE", "REP",
    ];

    let mut parsed: Vec<Parsed> = Vec::new();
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
            Some((candidate, rest))
                if !candidate.is_empty()
                    && candidate
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !(candidate.contains(',') || candidate.contains('[')) =>
            {
                (Some(candidate.to_string()), rest)
            }
            _ => (None, compact.as_str()),
        };
        if rest.is_empty() {
            parsed.push(Parsed {
                label,
                mnemonic: String::new(),
                operands: Vec::new(),
                rep_prefix: None,
            });
            continue;
        }
        let mut rep_prefix: Option<u8> = None;
        let mut rest = rest;
        for (prefix_text, prefix_byte) in [("REPNE", 0xF2u8), ("REPE", 0xF3), ("REP", 0xF3)] {
            if let Some(stripped) = rest.strip_prefix(prefix_text) {
                if stripped.starts_with("MOVS")
                    || stripped.starts_with("LODS")
                    || stripped.starts_with("STOS")
                    || stripped.starts_with("CMPS")
                    || stripped.starts_with("SCAS")
                {
                    rep_prefix = Some(prefix_byte);
                    rest = stripped;
                }
                break;
            }
        }
        let (mnemonic, operand_text) = match KNOWN.iter().find(|k| rest.starts_with(**k)) {
            Some(known) => (known.to_string(), &rest[known.len()..]),
            None => {
                let end = rest
                    .find(|c: char| !c.is_ascii_alphabetic())
                    .unwrap_or(rest.len());
                if end == 0 {
                    return Err(format!("bad operands for {rest}"));
                }
                (rest[..end].to_string(), &rest[end..])
            }
        };
        let operand_text = operand_text.strip_prefix(',').unwrap_or(operand_text);
        let mut operands = Vec::new();
        if !operand_text.is_empty() {
            for part in z_split_operands(operand_text) {
                operands.push(x_classify(&part).ok_or_else(|| x_bad(&mnemonic))?);
            }
        }
        parsed.push(Parsed {
            label,
            mnemonic,
            operands,
            rep_prefix,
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
            let dummy = |_: &AddrVal| Ok(pc);
            let encoded = x_encode(&line.mnemonic, &line.operands, &dummy, pc, line.rep_prefix)?;
            pc = pc.wrapping_add(encoded.len() as u16);
        }
    }

    let resolve = |value: &AddrVal| -> Result<u16, alloc::string::String> {
        match value {
            AddrVal::Num(n) => Ok(*n),
            AddrVal::Label(name) => labels
                .get(name)
                .copied()
                .ok_or_else(|| format!("unknown label {name}")),
        }
    };
    let mut out: Vec<u8> = Vec::new();
    let mut pc = base;
    for line in &parsed {
        if line.mnemonic.is_empty() {
            continue;
        }
        let encoded = x_encode(
            &line.mnemonic,
            &line.operands,
            &resolve,
            pc,
            line.rep_prefix,
        )?;
        pc = pc.wrapping_add(encoded.len() as u16);
        out.extend_from_slice(&encoded);
    }
    Ok(out)
}

// ---- ARM (classic 32-bit subset) ----

/// Link-register sentinel: execution stops when PC reaches it
/// (`MOV PC,LR` return path, mirroring the Python cabinet).
pub const ARM_SENTINEL: u32 = 0xFFFF_FFF0;

/// Classic ARM core (ARMv1/v2/v3-era instruction set, 32-bit model):
/// data processing with all shift forms, MUL/MLA/MLS and long
/// multiplies, word/byte/halfword/signed load-store, SWP, LDM/STM,
/// MRS/MSR, MOVW/MOVT, CLZ/REV/RBIT, UDIV/SDIV, BX/BLX. Memory is a
/// flat 64 KiB image (addresses wrap at 16 bits, like the 8086 core).
/// 26-bit legacy PC masking of ARMv1/v2 is not modelled; unimplemented
/// encodings halt execution. Reset state: R13 = 0x1000,
/// R14 = ARM_SENTINEL, CPSR = 0x10 (USR mode, flags clear).
#[derive(Debug)]
pub struct Arm {
    pub r: [u32; 16],
    cpsr: u32,
    spsr: u32,
    halted: bool,
    memory: alloc::vec::Vec<u8>,
}

impl Default for Arm {
    fn default() -> Self {
        Self::new()
    }
}

impl Arm {
    pub fn new() -> Self {
        let mut r = [0u32; 16];
        r[13] = 0x1000;
        r[14] = ARM_SENTINEL;
        Self {
            r,
            cpsr: 0x10,
            spsr: 0,
            halted: false,
            memory: alloc::vec![0; 65536],
        }
    }

    pub fn with_memory(memory: alloc::vec::Vec<u8>, pc: u16) -> Self {
        let mut cpu = Self::new();
        cpu.memory = memory;
        cpu.r[15] = pc as u32;
        cpu
    }

    pub fn into_memory(self) -> alloc::vec::Vec<u8> {
        self.memory
    }

    pub fn set_pc(&mut self, pc: u16) {
        self.r[15] = pc as u32;
    }

    fn read_byte(&self, addr: u32) -> u8 {
        self.memory[(addr & 0xFFFF) as usize]
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.memory[(addr & 0xFFFF) as usize] = value;
    }

    fn read_word(&self, addr: u32) -> u32 {
        let a = addr & 0xFFFF;
        let b = |i: u32| self.memory[((a + i) & 0xFFFF) as usize] as u32;
        b(0) | (b(1) << 8) | (b(2) << 16) | (b(3) << 24)
    }

    fn write_word(&mut self, addr: u32, value: u32) {
        let a = addr & 0xFFFF;
        for i in 0..4u32 {
            self.memory[((a + i) & 0xFFFF) as usize] = (value >> (8 * i)) as u8;
        }
    }

    fn flag_n(&self) -> bool {
        self.cpsr & 0x8000_0000 != 0
    }
    fn flag_z(&self) -> bool {
        self.cpsr & 0x4000_0000 != 0
    }
    fn flag_c(&self) -> bool {
        self.cpsr & 0x2000_0000 != 0
    }
    fn flag_v(&self) -> bool {
        self.cpsr & 0x1000_0000 != 0
    }

    fn set_flag_bits(
        &mut self,
        n: Option<bool>,
        z: Option<bool>,
        c: Option<bool>,
        v: Option<bool>,
    ) {
        let mut mask = 0u32;
        let mut apply = |bit: u32, value: Option<bool>| {
            if let Some(value) = value {
                mask |= bit;
                if value {
                    self.cpsr |= bit;
                } else {
                    self.cpsr &= !bit;
                }
            }
        };
        apply(0x8000_0000, n);
        apply(0x4000_0000, z);
        apply(0x2000_0000, c);
        apply(0x1000_0000, v);
        let _ = mask;
    }

    fn set_nz(&mut self, result: u32) {
        self.set_flag_bits(
            Some(result & 0x8000_0000 != 0),
            Some(result == 0),
            None,
            None,
        );
    }

    fn cond_true(&self, cond: u32) -> bool {
        let (n, z, c, v) = (self.flag_n(), self.flag_z(), self.flag_c(), self.flag_v());
        match cond & 0xF {
            0x0 => z,
            0x1 => !z,
            0x2 => c,
            0x3 => !c,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => c && !z,
            0x9 => !c || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && n == v,
            0xD => z || n != v,
            0xE => true,
            _ => false,
        }
    }

    /// Register read during execution: R15 reads as (address of the
    /// instruction being executed) + 8, since r[15] was pre-incremented
    /// past the fetched instruction.
    fn get_reg(&self, index: u32) -> u32 {
        if index == 15 {
            self.r[15].wrapping_add(4)
        } else {
            self.r[index as usize]
        }
    }

    fn set_reg(&mut self, index: u32, value: u32) {
        self.r[index as usize] = value;
    }

    fn shift_value(&self, value: u32, typ: u32, amount: u32, imm_form: bool) -> (u32, bool) {
        let carry = self.flag_c();
        match typ {
            0 => {
                // LSL
                if amount == 0 {
                    (value, carry)
                } else if amount < 32 {
                    (value << amount, (value >> (32 - amount)) & 1 != 0)
                } else if amount == 32 {
                    (0, value & 1 != 0)
                } else {
                    (0, false)
                }
            }
            1 => {
                // LSR
                if amount == 0 {
                    if imm_form {
                        (0, value & 0x8000_0000 != 0)
                    } else {
                        (value, carry)
                    }
                } else if amount < 32 {
                    (value >> amount, (value >> (amount - 1)) & 1 != 0)
                } else if amount == 32 {
                    (0, value & 0x8000_0000 != 0)
                } else {
                    (0, false)
                }
            }
            2 => {
                // ASR
                let signed = value as i32;
                if amount == 0 && imm_form {
                    (if signed < 0 { 0xFFFF_FFFF } else { 0 }, signed < 0)
                } else if amount == 0 {
                    (value, carry)
                } else if amount >= 32 {
                    (if signed < 0 { 0xFFFF_FFFF } else { 0 }, signed < 0)
                } else {
                    ((signed >> amount) as u32, (signed >> (amount - 1)) & 1 != 0)
                }
            }
            _ => {
                // ROR / RRX (imm_form with amount 0 encodes RRX)
                if amount == 0 {
                    if imm_form {
                        ((carry as u32) << 31 | (value >> 1), value & 1 != 0)
                    } else {
                        (value, carry)
                    }
                } else {
                    (
                        value.rotate_right(amount & 31),
                        (value >> ((amount - 1) & 31)) & 1 != 0,
                    )
                }
            }
        }
    }

    /// Operand2 field of a data-processing instruction: (value, carry).
    fn operand2(&self, instr: u32) -> (u32, bool) {
        if instr & 0x0200_0000 != 0 {
            // Immediate: 8-bit value rotated right by 2*rot.
            let imm8 = instr & 0xFF;
            let rot = (instr >> 8) & 0xF;
            let value = imm8.rotate_right(rot * 2);
            let carry = if rot == 0 {
                self.flag_c()
            } else {
                value & 0x8000_0000 != 0
            };
            (value, carry)
        } else {
            let rm = self.get_reg(instr & 0xF);
            let typ = (instr >> 5) & 0x3;
            if instr & 0x10 != 0 {
                // Register-specified shift.
                let amount = self.get_reg((instr >> 8) & 0xF) & 0xFF;
                self.shift_value(rm, typ, amount, false)
            } else {
                let amount = (instr >> 7) & 0x1F;
                self.shift_value(rm, typ, amount, true)
            }
        }
    }

    fn exec_dp(&mut self, instr: u32) {
        let opcode = (instr >> 21) & 0xF;
        let s_flag = instr & 0x0010_0000 != 0;
        let rn = (instr >> 16) & 0xF;
        let rd = (instr >> 12) & 0xF;
        let (op2, sh_carry) = self.operand2(instr);
        let a = self.get_reg(rn);
        let carry_in = self.flag_c();
        let is_test = matches!(opcode, 8..=11);
        let (result, carry, overflow): (u32, Option<bool>, Option<bool>) = match opcode {
            0 | 8 => (a & op2, Some(sh_carry), None), // AND / TST
            1 | 9 => (a ^ op2, Some(sh_carry), None), // EOR / TEQ
            2 | 10 => {
                // SUB / CMP
                let diff = a as i64 - op2 as i64;
                (
                    diff as u32,
                    Some(diff >= 0),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&diff)),
                )
            }
            3 => {
                // RSB
                let diff = op2 as i64 - a as i64;
                (
                    diff as u32,
                    Some(diff >= 0),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&diff)),
                )
            }
            4 | 11 => {
                // ADD / CMN
                let sum = a as u64 + op2 as u64;
                let signed = a as i32 as i64 + op2 as i32 as i64;
                (
                    sum as u32,
                    Some(sum > 0xFFFF_FFFF),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&signed)),
                )
            }
            5 => {
                // ADC
                let sum = a as u64 + op2 as u64 + carry_in as u64;
                let signed = a as i32 as i64 + op2 as i32 as i64 + carry_in as i64;
                (
                    sum as u32,
                    Some(sum > 0xFFFF_FFFF),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&signed)),
                )
            }
            6 => {
                // SBC: a - op2 - (1 - C)
                let borrow = (!carry_in) as i64;
                let diff = a as i64 - op2 as i64 - borrow;
                (
                    diff as u32,
                    Some(diff >= 0),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&diff)),
                )
            }
            7 => {
                // RSC: op2 - a - (1 - C)
                let borrow = (!carry_in) as i64;
                let diff = op2 as i64 - a as i64 - borrow;
                (
                    diff as u32,
                    Some(diff >= 0),
                    Some(!(i32::MIN as i64..=i32::MAX as i64).contains(&diff)),
                )
            }
            12 => (a | op2, Some(sh_carry), None),  // ORR
            13 => (op2, Some(sh_carry), None),      // MOV
            14 => (a & !op2, Some(sh_carry), None), // BIC
            _ => (!op2, Some(sh_carry), None),      // MVN
        };
        if s_flag || is_test {
            self.set_flag_bits(
                Some(result & 0x8000_0000 != 0),
                Some(result == 0),
                carry,
                overflow,
            );
        }
        if !is_test {
            self.set_reg(rd, result);
        }
    }

    fn offset_value(&self, instr: u32, reg_offset: bool) -> u32 {
        if reg_offset {
            let rm = self.get_reg(instr & 0xF);
            let typ = (instr >> 5) & 0x3;
            let amount = (instr >> 7) & 0x1F;
            self.shift_value(rm, typ, amount, true).0
        } else {
            instr & 0xFFF
        }
    }

    fn exec_load_store(&mut self, instr: u32, instr_pc: u32) {
        let load = instr & 0x0010_0000 != 0;
        let byte = instr & 0x0040_0000 != 0;
        let pre = instr & 0x0100_0000 != 0;
        let up = instr & 0x0080_0000 != 0;
        let wb = instr & 0x0020_0000 != 0;
        let reg_offset = instr & 0x0200_0000 != 0;
        let rn = (instr >> 16) & 0xF;
        let rd = (instr >> 12) & 0xF;
        let offset = self.offset_value(instr, reg_offset);
        let base = self.get_reg(rn);
        let addr = if pre {
            if up {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            }
        } else {
            base
        };
        if load {
            let value = if byte {
                self.read_byte(addr) as u32
            } else {
                self.read_word(addr)
            };
            self.set_reg(rd, value);
        } else {
            let value = if rd == 15 {
                instr_pc.wrapping_add(12)
            } else {
                self.get_reg(rd)
            };
            if byte {
                self.write_byte(addr, value as u8);
            } else {
                self.write_word(addr, value);
            }
        }
        if pre && wb {
            self.set_reg(rn, addr);
        } else if !pre {
            let new_base = if up {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            };
            self.set_reg(rn, new_base);
        }
    }

    fn exec_extra_load_store(&mut self, instr: u32) {
        let load = instr & 0x0010_0000 != 0;
        let pre = instr & 0x0100_0000 != 0;
        let up = instr & 0x0080_0000 != 0;
        let imm_form = instr & 0x0040_0000 != 0;
        let wb = instr & 0x0020_0000 != 0;
        let rn = (instr >> 16) & 0xF;
        let rd = (instr >> 12) & 0xF;
        let hop = (instr >> 4) & 0xF;
        let offset = if imm_form {
            (((instr >> 8) & 0xF) << 4) | (instr & 0xF)
        } else {
            self.get_reg(instr & 0xF)
        };
        let base = self.get_reg(rn);
        let addr = if pre {
            if up {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            }
        } else {
            base
        };
        match hop {
            0xB if load => {
                let value = self.read_byte(addr) as u32
                    | ((self.read_byte(addr.wrapping_add(1)) as u32) << 8);
                self.set_reg(rd, value);
            }
            0xB => {
                let value = self.get_reg(rd);
                self.write_byte(addr, value as u8);
                self.write_byte(addr.wrapping_add(1), (value >> 8) as u8);
            }
            0xD => {
                let value = self.read_byte(addr) as i8 as i32 as u32;
                self.set_reg(rd, value);
            }
            0xF => {
                let half = self.read_byte(addr) as u32
                    | ((self.read_byte(addr.wrapping_add(1)) as u32) << 8);
                let value = half as u16 as i16 as i32 as u32;
                self.set_reg(rd, value);
            }
            _ => {
                self.halted = true;
                return;
            }
        }
        if pre && wb {
            self.set_reg(rn, addr);
        } else if !pre {
            let new_base = if up {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            };
            self.set_reg(rn, new_base);
        }
    }

    fn exec_block_transfer(&mut self, instr: u32, instr_pc: u32) {
        let load = instr & 0x0010_0000 != 0;
        let pre = instr & 0x0100_0000 != 0;
        let up = instr & 0x0080_0000 != 0;
        let wb = instr & 0x0020_0000 != 0;
        let rn = (instr >> 16) & 0xF;
        let list = instr & 0xFFFF;
        let count = list.count_ones();
        if count == 0 {
            self.halted = true;
            return;
        }
        let base = self.get_reg(rn);
        // First transfer address and direction by mode (P/U).
        let (mut addr, step): (u32, i64) = match (pre, up) {
            (false, true) => (base, 4),                  // IA
            (true, true) => (base.wrapping_add(4), 4),   // IB
            (false, false) => (base, -4),                // DA
            (true, false) => (base.wrapping_sub(4), -4), // DB
        };
        for reg in 0..16u32 {
            if list & (1 << reg) == 0 {
                continue;
            }
            if load {
                let value = self.read_word(addr);
                self.set_reg(reg, value);
            } else {
                let value = if reg == 15 {
                    instr_pc.wrapping_add(12)
                } else {
                    self.get_reg(reg)
                };
                self.write_word(addr, value);
            }
            addr = addr.wrapping_add(step as u32);
        }
        if wb && !(load && list & (1 << rn) != 0) {
            let total = 4 * count;
            let new_base = if up {
                base.wrapping_add(total)
            } else {
                base.wrapping_sub(total)
            };
            self.set_reg(rn, new_base);
        }
    }

    fn exec_multiply(&mut self, instr: u32) {
        let s_flag = instr & 0x0010_0000 != 0;
        let rd = (instr >> 16) & 0xF;
        let rn = (instr >> 12) & 0xF;
        let rs = (instr >> 8) & 0xF;
        let rm = instr & 0xF;
        let top = (instr >> 21) & 0x7F;
        let (a, b) = (self.get_reg(rm), self.get_reg(rs));
        match top {
            0x00 | 0x01 | 0x03 => {
                // MUL / MLA / MLS
                let product = a.wrapping_mul(b);
                let result = match top {
                    0x00 => product,
                    0x01 => product.wrapping_add(self.get_reg(rn)),
                    _ => self.get_reg(rn).wrapping_sub(product),
                };
                if s_flag {
                    self.set_nz(result);
                }
                self.set_reg(rd, result);
            }
            0x02 => {
                // UMAAL: RdHi:RdLo += Rm*Rs (unsigned, carry-chaining)
                let acc_lo = self.get_reg(rn);
                let acc_hi = self.get_reg(rd);
                let product = a as u64 * b as u64;
                let lo = acc_lo as u64 + (product & 0xFFFF_FFFF);
                let carry = if lo > 0xFFFF_FFFF { 1u64 } else { 0 };
                let hi = acc_hi as u64 + (product >> 32) + carry;
                self.set_reg(rn, lo as u32);
                self.set_reg(rd, hi as u32);
            }
            0x04..=0x07 => {
                // Long multiply: U = top bit1, A = top bit0.
                let signed = top & 0x2 != 0;
                let accumulate = top & 0x1 != 0;
                let product: u64 = if signed {
                    (a as i32 as i64 * b as i32 as i64) as u64
                } else {
                    a as u64 * b as u64
                };
                let result = if accumulate {
                    let acc = (self.get_reg(rd) as u64) << 32 | self.get_reg(rn) as u64;
                    acc.wrapping_add(product)
                } else {
                    product
                };
                if s_flag {
                    self.set_flag_bits(
                        Some(result & 0x8000_0000_0000_0000 != 0),
                        Some(result == 0),
                        None,
                        None,
                    );
                }
                self.set_reg(rn, result as u32);
                self.set_reg(rd, (result >> 32) as u32);
            }
            _ => self.halted = true,
        }
    }

    fn exec_psr_transfer(&mut self, instr: u32) {
        // MRS: bits27-20 = 00010R00, bits19-16 = 1111, bits11-0 = 0.
        if ((instr >> 20) & 0xF8) == 0x10
            && (instr >> 21) & 1 == 0
            && (instr >> 16) & 0xF == 0xF
            && instr & 0xFFF == 0
        {
            let rd = (instr >> 12) & 0xF;
            let value = if instr & 0x0040_0000 != 0 {
                self.spsr
            } else {
                self.cpsr
            };
            self.set_reg(rd, value);
            return;
        }
        // MSR register: bits27-20 = 00010R10, Rd field = 1111, bits11-4 = 0.
        if ((instr >> 20) & 0xF8) == 0x10
            && (instr >> 21) & 1 == 1
            && (instr >> 12) & 0xF == 0xF
            && (instr >> 4) & 0xFF == 0
        {
            let mask = (instr >> 16) & 0xF;
            let value = self.get_reg(instr & 0xF);
            self.write_psr_fields(instr & 0x0040_0000 != 0, mask, value);
            return;
        }
        // MSR immediate: bits27-20 = 00110R10, bits15-12 = 1111.
        if ((instr >> 20) & 0xFF) & 0xFB == 0x32 && (instr >> 12) & 0xF == 0xF {
            let mask = (instr >> 16) & 0xF;
            let value = (instr & 0xFF).rotate_right(((instr >> 8) & 0xF) * 2);
            self.write_psr_fields(instr & 0x0040_0000 != 0, mask, value);
            return;
        }
        self.halted = true;
    }

    fn write_psr_fields(&mut self, spsr: bool, mask: u32, value: u32) {
        let target = if spsr { &mut self.spsr } else { &mut self.cpsr };
        if mask & 0x8 != 0 {
            *target = (*target & 0x00FF_FFFF) | (value & 0xFF00_0000);
        }
        if mask & 0x4 != 0 {
            *target = (*target & 0xFF00_FFFF) | (value & 0x00FF_0000);
        }
        if mask & 0x2 != 0 {
            *target = (*target & 0xFFFF_00FF) | (value & 0x0000_FF00);
        }
        if mask & 0x1 != 0 {
            *target = (*target & 0xFFFF_FF00) | (value & 0x0000_00FF);
        }
    }

    fn exec_media_unary(&mut self, instr: u32) -> bool {
        // REV family / CLZ / UDIV / SDIV space (bits27-25 = 011 or 000
        // media forms); returns false when the encoding is not ours.
        let rd = (instr >> 12) & 0xF;
        let rm = instr & 0xF;
        let hi8 = (instr >> 20) & 0xFF;
        let mid = (instr >> 8) & 0xF;
        let lo = (instr >> 4) & 0xF;
        if hi8 == 0x16 && mid == 0xF && lo == 0x1 {
            // CLZ
            let value = self.get_reg(rm).leading_zeros();
            self.set_reg(rd, value);
            return true;
        }
        if mid == 0xF {
            match (hi8, lo) {
                (0x6B, 0x3) => {
                    self.set_reg(rd, self.get_reg(rm).swap_bytes());
                    return true;
                }
                (0x6B, 0xB) => {
                    let v = self.get_reg(rm);
                    let swapped = ((v & 0x00FF_00FF) << 8) | ((v & 0xFF00_FF00) >> 8);
                    self.set_reg(rd, swapped);
                    return true;
                }
                (0x6F, 0xB) => {
                    let v = self.get_reg(rm);
                    let swapped = ((v & 0x00FF_00FF) << 8) | ((v & 0xFF00_FF00) >> 8);
                    let half = (swapped & 0xFFFF) as u16 as i16 as i32 as u32;
                    self.set_reg(rd, half);
                    return true;
                }
                (0x6F, 0x3) => {
                    self.set_reg(rd, self.get_reg(rm).reverse_bits());
                    return true;
                }
                _ => {}
            }
        }
        if hi8 == 0x71 || hi8 == 0x73 {
            // SDIV (0x71) / UDIV (0x73): Rd(19-16) = dividend / divisor(11-8)
            let dividend = self.get_reg((instr >> 16) & 0xF);
            let divisor = self.get_reg((instr >> 8) & 0xF);
            let result = if divisor == 0 {
                0
            } else if hi8 == 0x71 {
                (dividend as i32).wrapping_div(divisor as i32) as u32
            } else {
                dividend / divisor
            };
            self.set_reg((instr >> 16) & 0xF, result);
            return true;
        }
        false
    }
}

impl Cpu for Arm {
    fn read(&self, addr: u16) -> u8 {
        self.read_byte(addr as u32)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.write_byte(addr as u32, value);
    }

    fn is_halted(&self) -> bool {
        self.halted
    }

    fn step(&mut self) -> bool {
        if self.halted {
            return false;
        }
        let instr_pc = self.r[15];
        if instr_pc == ARM_SENTINEL {
            self.halted = true;
            return false;
        }
        let instr = self.read_word(instr_pc);
        self.r[15] = instr_pc.wrapping_add(4);
        let cond = instr >> 28;
        if cond != 0xE && !self.cond_true(cond) {
            return true;
        }
        // SWI/SVC: halt (used as the planted sentinel word too).
        if (instr >> 24) & 0xF == 0xF {
            self.halted = true;
            return false;
        }
        // BX / BLX register.
        if instr & 0x0FFF_FFF0 == 0x012F_FF10 {
            let target = self.get_reg(instr & 0xF);
            self.r[15] = target;
            return true;
        }
        if instr & 0x0FFF_FFF0 == 0x012F_FF30 {
            let target = self.get_reg(instr & 0xF);
            self.r[14] = self.r[15];
            self.r[15] = target;
            return true;
        }
        // MOVW / MOVT (before data-processing immediate).
        let top8 = (instr >> 20) & 0xFF;
        if top8 == 0x30 || top8 == 0x34 {
            let rd = (instr >> 12) & 0xF;
            let imm16 = (((instr >> 4) & 0xF) << 12) | (instr & 0xFFF);
            if top8 == 0x30 {
                self.set_reg(rd, imm16);
            } else {
                let old = self.get_reg(rd);
                self.set_reg(rd, (old & 0xFFFF) | (imm16 << 16));
            }
            return true;
        }
        let op_class = (instr >> 25) & 0x7;
        // Multiply / swap / extra-load-store space: bits27-25 = 000
        // with bits7 and 4 set.
        if op_class == 0 && instr & 0x80 != 0 && instr & 0x10 != 0 {
            if (instr >> 4) & 0xF == 0x9 {
                // Multiply family (check SWP first: bits21-20 = 00
                // and bits11-8 = 0000 within the 00010 space).
                if (instr >> 23) & 0x1F == 0x02
                    && (instr >> 20) & 0x3 == 0
                    && (instr >> 8) & 0xF == 0
                {
                    // SWP/SWPB
                    let byte = instr & 0x0040_0000 != 0;
                    let rn = (instr >> 16) & 0xF;
                    let rd = (instr >> 12) & 0xF;
                    let rm = instr & 0xF;
                    let addr = self.get_reg(rn);
                    let old = if byte {
                        self.read_byte(addr) as u32
                    } else {
                        self.read_word(addr)
                    };
                    let new_val = self.get_reg(rm);
                    if byte {
                        self.write_byte(addr, new_val as u8);
                    } else {
                        self.write_word(addr, new_val);
                    }
                    self.set_reg(rd, old);
                    return true;
                }
                self.exec_multiply(instr);
                return !self.halted;
            }
            // Media unary (CLZ/REV/UDIV/SDIV) before extra load/store:
            if self.exec_media_unary(instr) {
                return true;
            }
            self.exec_extra_load_store(instr);
            return !self.halted;
        }
        // Media forms with bits27-25 = 011 and bit4 set (REV etc. live
        // here too when not caught above; also CLZ).
        if op_class == 3 && instr & 0x10 != 0 && self.exec_media_unary(instr) {
            return true;
        }
        // CLZ (bits27-20 = 00010110, bits11-8 = 1111, bits7-4 = 0001);
        // its bit7 is clear, so it misses the multiply-space gate above.
        if (instr >> 20) & 0xFF == 0x16 && (instr >> 8) & 0xF == 0xF && (instr >> 4) & 0xF == 0x1 {
            self.exec_media_unary(instr);
            return true;
        }
        // MRS (Rd in bits15-12, source field 1111 in bits19-16).
        if ((instr >> 20) & 0xF8) == 0x10
            && (instr >> 21) & 1 == 0
            && (instr >> 16) & 0xF == 0xF
            && instr & 0xFFF == 0
        {
            self.exec_psr_transfer(instr);
            return !self.halted;
        }
        // MSR register form (1111 in bits15-12).
        if (instr >> 23) & 0x1F == 0x02 && (instr >> 12) & 0xF == 0xF {
            self.exec_psr_transfer(instr);
            return !self.halted;
        }
        if ((instr >> 20) & 0xFF) & 0xFB == 0x32 && (instr >> 12) & 0xF == 0xF {
            self.exec_psr_transfer(instr);
            return !self.halted;
        }
        match op_class {
            0b000 | 0b001 => {
                // Data processing (immediate or register operand2).
                // Register-shift-by-register with bit4 set was handled
                // above only in the multiply space; plain DP with
                // bit7=0 also lands here.
                self.exec_dp(instr);
                true
            }
            0b010 | 0b011 => {
                // Load/store word/byte (register offset has bit4 = 0;
                // bit4 = 1 forms were handled as media above).
                if op_class == 0b011 && instr & 0x10 != 0 {
                    self.halted = true;
                    return false;
                }
                self.exec_load_store(instr, instr_pc);
                true
            }
            0b100 => {
                self.exec_block_transfer(instr, instr_pc);
                !self.halted
            }
            0b101 => {
                // Branch / branch-with-link.
                let imm24 = (instr & 0xFF_FFFF) as i32;
                let offset = (imm24 << 8) >> 8;
                let target = instr_pc.wrapping_add(8).wrapping_add((offset << 2) as u32);
                if instr & 0x0100_0000 != 0 {
                    self.r[14] = self.r[15];
                }
                self.r[15] = target;
                true
            }
            _ => {
                self.halted = true;
                false
            }
        }
    }
}

// ---- ARM assembler (classic subset) ----

const ARM_BASES: &[&str] = &[
    "AND", "EOR", "SUB", "RSB", "ADD", "ADC", "SBC", "RSC", "TST", "TEQ", "CMP", "CMN", "ORR",
    "MOV", "BIC", "MVN", "LSL", "LSR", "ASR", "ROR", "RRX", "MUL", "MLA", "MLS", "UMULL", "UMLAL",
    "SMULL", "SMLAL", "UMAAL", "LDR", "STR", "LDRB", "STRB", "LDRH", "STRH", "LDRSB", "LDRSH",
    "LDM", "LDMIA", "LDMIB", "LDMDA", "LDMDB", "LDMFD", "LDMED", "LDMFA", "LDMEA", "STM", "STMIA",
    "STMIB", "STMDA", "STMDB", "STMFD", "STMED", "STMFA", "STMEA", "SWP", "SWPB", "MRS", "MSR",
    "CLZ", "REV", "REV16", "REVSH", "RBIT", "UDIV", "SDIV", "MOVW", "MOVT", "B", "BL", "BX", "BLX",
    "ADR", "SWI", "SVC", "NOP", "RET", "PUSH", "POP",
];

const ARM_CONDS: &[(&str, u32)] = &[
    ("EQ", 0x0),
    ("NE", 0x1),
    ("CS", 0x2),
    ("HS", 0x2),
    ("CC", 0x3),
    ("LO", 0x3),
    ("MI", 0x4),
    ("PL", 0x5),
    ("VS", 0x6),
    ("VC", 0x7),
    ("HI", 0x8),
    ("LS", 0x9),
    ("GE", 0xA),
    ("LT", 0xB),
    ("GT", 0xC),
    ("LE", 0xD),
    ("AL", 0xE),
];

fn arm_cond_code(text: &str) -> Option<u32> {
    ARM_CONDS.iter().find(|(n, _)| *n == text).map(|(_, c)| *c)
}

/// Splits a mnemonic token into (base, cond, s_flag), mirroring the
/// cabinet assembler's rules using only the classic bases above.
fn arm_split_mnemonic(token: &str) -> Option<(alloc::string::String, u32, bool)> {
    if ARM_BASES.contains(&token) {
        return Some((token.to_string(), 0xE, false));
    }
    if let Some(rest) = token.strip_suffix('S') {
        if ARM_BASES.contains(&rest) {
            return Some((rest.to_string(), 0xE, true));
        }
        if rest.len() > 2 {
            let (head, tail) = rest.split_at(rest.len() - 2);
            if let Some(cond) = arm_cond_code(tail) {
                if ARM_BASES.contains(&head) {
                    return Some((head.to_string(), cond, true));
                }
            }
        }
    }
    if token.len() > 2 {
        let (head, tail) = token.split_at(token.len() - 2);
        if let Some(cond) = arm_cond_code(tail) {
            if ARM_BASES.contains(&head) {
                return Some((head.to_string(), cond, false));
            }
        }
    }
    None
}

fn arm_reg(token: &str) -> Option<u32> {
    match token {
        "SP" => Some(13),
        "LR" => Some(14),
        "PC" => Some(15),
        "FP" => Some(11),
        _ => {
            let digits = token.strip_prefix('R')?;
            if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            match digits.parse::<u32>() {
                Ok(n) if n <= 15 => Some(n),
                _ => None,
            }
        }
    }
}

fn parse_arm_number(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let (sign, digits) = if let Some(rest) = text.strip_prefix('-') {
        (-1i64, rest)
    } else if let Some(rest) = text.strip_prefix('+') {
        (1i64, rest)
    } else {
        (1i64, text)
    };
    let (radix, digits) = if let Some(hex) = digits.strip_prefix('$') {
        (16, hex)
    } else if let Some(bin) = digits.strip_prefix('%') {
        (2, bin)
    } else if let Some(hex) = digits.strip_prefix("0X") {
        (16, hex)
    } else {
        (10, digits)
    };
    if digits.is_empty() {
        return None;
    }
    u64::from_str_radix(digits, radix)
        .ok()
        .map(|v| sign * v as i64)
}

fn arm_value(
    token: &str,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
) -> Result<i64, alloc::string::String> {
    if let Some(n) = parse_arm_number(token) {
        return Ok(n);
    }
    labels
        .get(token)
        .map(|v| *v as i64)
        .ok_or_else(|| alloc::format!("unknown label {token}"))
}

fn arm_rotated_imm(value: u32) -> Option<u32> {
    for rot in 0..16u32 {
        let rotated = value.rotate_left(rot * 2);
        if rotated <= 0xFF {
            return Some((rot << 8) | rotated);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
enum AShift {
    Imm(u32),
    Reg(u32),
    Rrx,
}

fn arm_parse_shift(
    text: &str,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
) -> Result<(u32, AShift), alloc::string::String> {
    if text == "RRX" {
        return Ok((3, AShift::Rrx));
    }
    for (name, typ) in [("LSL", 0u32), ("LSR", 1), ("ASR", 2), ("ROR", 3)] {
        if let Some(rest) = text.strip_prefix(name) {
            return if let Some(digits) = rest.strip_prefix('#') {
                Ok((typ, AShift::Imm((arm_value(digits, labels)? & 0xFF) as u32)))
            } else if let Some(reg) = arm_reg(rest) {
                Ok((typ, AShift::Reg(reg)))
            } else {
                Err(alloc::format!("bad ARM shift {text}"))
            };
        }
    }
    Err(alloc::format!("bad ARM shift {text}"))
}

fn arm_encode_op2(
    ops: &[alloc::string::String],
    idx: usize,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
    mnemonic: &str,
) -> Result<u32, alloc::string::String> {
    let text = &ops[idx];
    if let Some(digits) = text.strip_prefix('#') {
        let value = arm_value(digits, labels)? as u32;
        return arm_rotated_imm(value).ok_or_else(|| arm_bad(mnemonic));
    }
    let rm = arm_reg(text).ok_or_else(|| arm_bad(mnemonic))?;
    if ops.len() > idx + 1 {
        let (typ, amount) = arm_parse_shift(&ops[idx + 1], labels)?;
        return Ok(match amount {
            AShift::Rrx => (3 << 5) | rm,
            AShift::Imm(n) => ((n & 31) << 7) | (typ << 5) | rm,
            AShift::Reg(rs) => (rs << 8) | (typ << 5) | (1 << 4) | rm,
        });
    }
    Ok(rm)
}

struct AMem {
    rn: u32,
    rm: Option<u32>,
    offset: i64,
    shift: Option<(u32, AShift)>,
    pre: bool,
    up: bool,
    wb: bool,
}

/// Parses a memory operand starting at ops[idx] (mirrors the cabinet
/// `_parse_mem32`): `[Rn]`, `[Rn, #off]`, `[Rn, Rm, shift]`, with `!`
/// writeback, plus post-indexed forms split into following operands.
/// Returns (mem, operands consumed from idx).
fn arm_parse_mem(
    ops: &[alloc::string::String],
    idx: usize,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
    mnemonic: &str,
) -> Result<(AMem, usize), alloc::string::String> {
    let err = || arm_bad(mnemonic);
    let mut text = ops.get(idx).ok_or_else(err)?.clone();
    let mut wb = false;
    if let Some(stripped) = text.strip_suffix('!') {
        wb = true;
        text = stripped.to_string();
    }
    let inner = text
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .ok_or_else(err)?;
    let parts = a_split_top(inner);
    let rn = arm_reg(&parts[0]).ok_or_else(err)?;
    let post = ops.len() > idx + 1;
    let mut mem = AMem {
        rn,
        rm: None,
        offset: 0,
        shift: None,
        pre: !post,
        up: true,
        wb,
    };
    let mut consumed = 1usize;
    if post {
        let off_text = ops[idx + 1].clone();
        consumed = 2;
        if let Some(digits) = off_text.strip_prefix('#') {
            mem.offset = arm_value(digits, labels)?;
            if mem.offset < 0 {
                mem.up = false;
                mem.offset = -mem.offset;
            }
        } else {
            let (sign, reg_text) = if let Some(r) = off_text.strip_prefix('-') {
                (false, r)
            } else if let Some(r) = off_text.strip_prefix('+') {
                (true, r)
            } else {
                (true, off_text.as_str())
            };
            mem.up = sign;
            mem.rm = Some(arm_reg(reg_text).ok_or_else(err)?);
            if ops.len() > idx + 2 {
                mem.shift = Some(arm_parse_shift(&ops[idx + 2], labels)?);
                consumed = 3;
            }
        }
    } else if parts.len() > 1 {
        let off_text = &parts[1];
        if let Some(digits) = off_text.strip_prefix('#') {
            mem.offset = arm_value(digits, labels)?;
            if mem.offset < 0 {
                mem.up = false;
                mem.offset = -mem.offset;
            }
        } else {
            let (sign, reg_text) = if let Some(r) = off_text.strip_prefix('-') {
                (false, r)
            } else if let Some(r) = off_text.strip_prefix('+') {
                (true, r)
            } else {
                (true, off_text.as_str())
            };
            mem.up = sign;
            mem.rm = Some(arm_reg(reg_text).ok_or_else(err)?);
            if parts.len() > 2 {
                mem.shift = Some(arm_parse_shift(&parts[2], labels)?);
            }
        }
    }
    Ok((mem, consumed))
}

fn arm_reg_offset_bits(mem: &AMem, mnemonic: &str) -> Result<u32, alloc::string::String> {
    let rm = mem.rm.unwrap_or(0);
    match &mem.shift {
        None => Ok(rm),
        Some((typ, AShift::Imm(n))) => Ok(((n & 31) << 7) | (typ << 5) | rm),
        Some(_) => Err(arm_bad(mnemonic)),
    }
}

fn arm_parse_reglist(text: &str, mnemonic: &str) -> Result<(u32, bool), alloc::string::String> {
    let err = || arm_bad(mnemonic);
    let (text, s_bit) = match text.strip_suffix('^') {
        Some(t) => (t, true),
        None => (text, false),
    };
    let inner = text
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .ok_or_else(err)?;
    let mut mask = 0u32;
    for item in inner.split(',') {
        if item.is_empty() {
            continue;
        }
        if let Some((a, b)) = item.split_once('-') {
            let ra = arm_reg(a).ok_or_else(err)?;
            let rb = arm_reg(b).ok_or_else(err)?;
            if rb < ra {
                return Err(err());
            }
            for r in ra..=rb {
                mask |= 1 << r;
            }
        } else {
            mask |= 1 << arm_reg(item).ok_or_else(err)?;
        }
    }
    Ok((mask, s_bit))
}

/// Splits on top-level commas (inside [] and {} nesting is kept).
fn a_split_top(text: &str) -> alloc::vec::Vec<alloc::string::String> {
    let mut parts = alloc::vec::Vec::new();
    let mut depth = 0i32;
    let mut current = alloc::string::String::new();
    for ch in text.chars() {
        match ch {
            '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ']' | '}' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => parts.push(core::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    if !current.is_empty() || !parts.is_empty() {
        parts.push(current);
    }
    parts
}

fn arm_bad(mnemonic: &str) -> alloc::string::String {
    alloc::format!("bad operands for {mnemonic}")
}

fn arm_encode(
    base: &str,
    cond: u32,
    s_flag: bool,
    ops: &[alloc::string::String],
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
    pc: u32,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    let err = || arm_bad(base);
    let reg = |i: usize| -> Result<u32, alloc::string::String> {
        ops.get(i).and_then(|t| arm_reg(t)).ok_or_else(&err)
    };
    let val = |i: usize| -> Result<i64, alloc::string::String> {
        let text = ops.get(i).ok_or_else(&err)?;
        let digits = text.strip_prefix('#').unwrap_or(text);
        arm_value(digits, labels)
    };
    let word: u32 = match base {
        "NOP" => {
            if !ops.is_empty() {
                return Err(err());
            }
            0xE1A0_0000
        }
        "RET" => {
            if !ops.is_empty() {
                return Err(err());
            }
            0xE1A0_F00E
        }
        "BX" => {
            if ops.len() != 1 {
                return Err(err());
            }
            0x012F_FF10 | reg(0)?
        }
        "BLX" => {
            if ops.len() != 1 {
                return Err(err());
            }
            match arm_reg(&ops[0]) {
                Some(rm) => 0x012F_FF30 | rm,
                None => {
                    let delta = val(0)? - (pc as i64 + 8);
                    if delta & 1 != 0 || !(-(1i64 << 25)..(1i64 << 25)).contains(&delta) {
                        return Err(err());
                    }
                    let h = ((delta >> 1) & 1) as u32;
                    return Ok(
                        (0xFA00_0000 | (h << 24) | ((delta >> 2) as u32 & 0xFF_FFFF))
                            .to_le_bytes()
                            .to_vec(),
                    );
                }
            }
        }
        "B" | "BL" => {
            if ops.len() != 1 {
                return Err(err());
            }
            let delta = val(0)? - (pc as i64 + 8);
            if !(-(1i64 << 25)..(1i64 << 25)).contains(&delta) {
                return Err(err());
            }
            0x0A00_0000
                | (if base == "BL" { 0x0100_0000 } else { 0 })
                | ((delta >> 2) as u32 & 0xFF_FFFF)
        }
        "ADR" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let delta = val(1)? - (pc as i64 + 8);
            let opcode: u32 = if delta >= 0 { 4 } else { 2 };
            let imm = arm_rotated_imm(delta.unsigned_abs() as u32).ok_or_else(err)?;
            (opcode << 21) | (15 << 16) | (rd << 12) | (1 << 25) | imm
        }
        "LSL" | "LSR" | "ASR" | "ROR" => {
            if ops.len() != 3 {
                return Err(err());
            }
            let rd = reg(0)?;
            let rm = reg(1)?;
            let typ = match base {
                "LSL" => 0,
                "LSR" => 1,
                "ASR" => 2,
                _ => 3,
            };
            let amount = &ops[2];
            let shift_bits = if let Some(digits) = amount.strip_prefix('#') {
                ((arm_value(digits, labels)? & 0xFF) as u32 & 31) << 7
            } else {
                let rs = arm_reg(amount).ok_or_else(err)?;
                (rs << 8) | (1 << 4)
            };
            0x01A0_0000 | ((s_flag as u32) << 20) | (rd << 12) | shift_bits | (typ << 5) | rm
        }
        "RRX" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let rm = reg(1)?;
            0x01A0_0000 | ((s_flag as u32) << 20) | (rd << 12) | (3 << 5) | rm
        }
        "MOVW" | "MOVT" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let imm = (val(1)? & 0xFFFF) as u32;
            let opb: u32 = if base == "MOVW" {
                0x0300_0000
            } else {
                0x0340_0000
            };
            opb | (((imm >> 12) & 0xF) << 16) | (rd << 12) | (imm & 0xFFF)
        }
        "MUL" | "MLA" | "MLS" => {
            let rd = reg(0)?;
            let rm = reg(1)?;
            let rs = reg(2)?;
            if base == "MUL" {
                if ops.len() != 3 {
                    return Err(err());
                }
                0x0000_0090 | ((s_flag as u32) << 20) | (rd << 16) | (rs << 8) | rm
            } else {
                if ops.len() != 4 {
                    return Err(err());
                }
                let rn = reg(3)?;
                let opb: u32 = if base == "MLA" {
                    0x0020_0090
                } else {
                    0x0060_0090
                };
                opb | ((s_flag as u32) << 20) | (rd << 16) | (rn << 12) | (rs << 8) | rm
            }
        }
        "UMULL" | "UMLAL" | "SMULL" | "SMLAL" | "UMAAL" => {
            if ops.len() != 4 {
                return Err(err());
            }
            let rdlo = reg(0)?;
            let rdhi = reg(1)?;
            let rm = reg(2)?;
            let rs = reg(3)?;
            let opb: u32 = match base {
                "UMULL" => 0x0080_0090,
                "UMLAL" => 0x00A0_0090,
                "SMULL" => 0x00C0_0090,
                "SMLAL" => 0x00E0_0090,
                _ => 0x0040_0090,
            };
            let s_bit = s_flag && base != "UMAAL";
            opb | ((s_bit as u32) << 20) | (rdhi << 16) | (rdlo << 12) | (rs << 8) | rm
        }
        "CLZ" | "REV" | "REV16" | "REVSH" | "RBIT" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let opb: u32 = match base {
                "CLZ" => 0x016F_0F10,
                "REV" => 0x06BF_0F30,
                "REV16" => 0x06BF_0FB0,
                "REVSH" => 0x06FF_0FB0,
                _ => 0x06FF_0F30,
            };
            opb | (reg(0)? << 12) | reg(1)?
        }
        "UDIV" | "SDIV" => {
            if ops.len() != 3 {
                return Err(err());
            }
            let opb: u32 = if base == "UDIV" {
                0x0730_F010
            } else {
                0x0710_F010
            };
            opb | (reg(0)? << 16) | (reg(2)? << 8) | reg(1)?
        }
        "AND" | "EOR" | "SUB" | "RSB" | "ADD" | "ADC" | "SBC" | "RSC" | "TST" | "TEQ" | "CMP"
        | "CMN" | "ORR" | "MOV" | "BIC" | "MVN" => {
            let opcode: u32 = match base {
                "AND" => 0,
                "EOR" => 1,
                "SUB" => 2,
                "RSB" => 3,
                "ADD" => 4,
                "ADC" => 5,
                "SBC" => 6,
                "RSC" => 7,
                "TST" => 8,
                "TEQ" => 9,
                "CMP" => 10,
                "CMN" => 11,
                "ORR" => 12,
                "MOV" => 13,
                "BIC" => 14,
                _ => 15,
            };
            let is_test = matches!(base, "TST" | "TEQ" | "CMP" | "CMN");
            let (rd, rn, op2_idx) = if matches!(base, "MOV" | "MVN") {
                (reg(0)?, 0, 1)
            } else if is_test {
                (0, reg(0)?, 1)
            } else {
                (reg(0)?, reg(1)?, 2)
            };
            if ops.len() < op2_idx + 1 || ops.len() > op2_idx + 2 {
                return Err(err());
            }
            let op2_text = &ops[op2_idx];
            let (imm_flag, op2) = if let Some(digits) = op2_text.strip_prefix('#') {
                let value = arm_value(digits, labels)? as u32;
                (1u32, arm_rotated_imm(value).ok_or_else(&err)?)
            } else {
                (0u32, arm_encode_op2(ops, op2_idx, labels, base)?)
            };
            let s_bit = s_flag || is_test;
            (opcode << 21)
                | ((s_bit as u32) << 20)
                | (rn << 16)
                | (rd << 12)
                | (imm_flag << 25)
                | op2
        }
        "LDR" | "STR" | "LDRB" | "STRB" => {
            if ops.len() < 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let (mem, off_bits, pre, up, wb, rn) = if !ops[1].starts_with('[') {
                if base != "LDR" && base != "LDRB" {
                    return Err(err());
                }
                let delta = val(1)? - (pc as i64 + 8);
                if delta & 3 != 0 || !(-0x1000..=0xFFF).contains(&delta) {
                    return Err(err());
                }
                // (tag unused below; fields inlined)
                (
                    0u32,
                    delta.unsigned_abs() as u32,
                    1u32,
                    delta >= 0,
                    false,
                    15u32,
                )
            } else {
                let (parsed, consumed) = arm_parse_mem(ops, 1, labels, base)?;
                if consumed != ops.len() - 1 {
                    return Err(err());
                }
                let off_bits = if parsed.rm.is_none() {
                    if !(0..=0xFFF).contains(&parsed.offset) {
                        return Err(err());
                    }
                    parsed.offset as u32
                } else {
                    arm_reg_offset_bits(&parsed, base)?
                };
                let i_flag = parsed.rm.is_some() as u32;
                (
                    i_flag,
                    off_bits,
                    parsed.pre as u32,
                    parsed.up,
                    parsed.pre && parsed.wb,
                    parsed.rn,
                )
            };
            let byte = matches!(base, "LDRB" | "STRB") as u32;
            let load = matches!(base, "LDR" | "LDRB") as u32;
            0x0400_0000
                | (mem << 25)
                | (pre << 24)
                | ((up as u32) << 23)
                | (byte << 22)
                | ((wb as u32) << 21)
                | (load << 20)
                | (rn << 16)
                | (rd << 12)
                | off_bits
        }
        "LDRH" | "STRH" | "LDRSB" | "LDRSH" => {
            if ops.len() < 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let (parsed, consumed) = arm_parse_mem(ops, 1, labels, base)?;
            if consumed != ops.len() - 1 || parsed.shift.is_some() {
                return Err(err());
            }
            let load = base.starts_with("LDR") as u32;
            let hop: u32 = match base {
                "STRH" | "LDRH" => 0xB,
                "LDRSB" => 0xD,
                _ => 0xF,
            };
            let (i_flag, off_bits) = if let Some(rm) = parsed.rm {
                (0u32, rm)
            } else {
                if !(0..=0xFF).contains(&parsed.offset) {
                    return Err(err());
                }
                let off = parsed.offset as u32;
                (1u32, (((off & 0xF0) << 4) | (off & 0xF)))
            };
            ((parsed.pre as u32) << 24)
                | ((parsed.up as u32) << 23)
                | (i_flag << 22)
                | (((parsed.pre && parsed.wb) as u32) << 21)
                | (load << 20)
                | (parsed.rn << 16)
                | (rd << 12)
                | (hop << 4)
                | off_bits
        }
        "LDM" | "LDMIA" | "LDMIB" | "LDMDA" | "LDMDB" | "LDMFD" | "LDMED" | "LDMFA" | "LDMEA"
        | "STM" | "STMIA" | "STMIB" | "STMDA" | "STMDB" | "STMFD" | "STMED" | "STMFA" | "STMEA"
        | "PUSH" | "POP" => {
            let (load, mode, rn, wb, list_text) = if base == "PUSH" {
                if ops.len() != 1 {
                    return Err(err());
                }
                (false, "DB", 13u32, true, ops[0].clone())
            } else if base == "POP" {
                if ops.len() != 1 {
                    return Err(err());
                }
                (true, "IA", 13u32, true, ops[0].clone())
            } else {
                if ops.len() != 2 {
                    return Err(err());
                }
                let load = base.starts_with("LDM");
                let mut mode = if base.len() > 3 { &base[3..] } else { "IA" };
                let aliases: &[(&str, &str)] = if load {
                    &[("FD", "IA"), ("ED", "IB"), ("FA", "DA"), ("EA", "DB")]
                } else {
                    &[("FD", "DB"), ("ED", "DA"), ("FA", "IB"), ("EA", "IA")]
                };
                for (alias, real) in aliases {
                    if mode == *alias {
                        mode = real;
                    }
                }
                let base_text = &ops[0];
                let (rn_text, wb) = match base_text.strip_suffix('!') {
                    Some(t) => (t, true),
                    None => (base_text.as_str(), false),
                };
                (
                    load,
                    mode,
                    arm_reg(rn_text).ok_or_else(err)?,
                    wb,
                    ops[1].clone(),
                )
            };
            let (p_flag, u_flag) = match mode {
                "IA" => (0, 1),
                "IB" => (1, 1),
                "DA" => (0, 0),
                "DB" => (1, 0),
                _ => return Err(err()),
            };
            let (mask, s_bit) = arm_parse_reglist(&list_text, base)?;
            0x0800_0000
                | (p_flag << 24)
                | (u_flag << 23)
                | ((s_bit as u32) << 22)
                | ((wb as u32) << 21)
                | ((load as u32) << 20)
                | (rn << 16)
                | mask
        }
        "MRS" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let base_word: u32 = match ops[1].as_str() {
                "CPSR" => 0x010F_0000,
                "SPSR" => 0x014F_0000,
                _ => return Err(err()),
            };
            base_word | (rd << 12)
        }
        "MSR" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let psr = &ops[0];
            let (r_bit, fields): (u32, &str) = if let Some(f) = psr.strip_prefix("CPSR") {
                (0, f)
            } else if let Some(f) = psr.strip_prefix("SPSR") {
                (1, f)
            } else {
                return Err(err());
            };
            let fields = fields.strip_prefix('_').unwrap_or(fields);
            let mask: u32 = if fields.is_empty() {
                0xF
            } else {
                let mut m = 0u32;
                for ch in fields.chars() {
                    m |= match ch {
                        'C' => 1,
                        'X' => 2,
                        'S' => 4,
                        'F' => 8,
                        _ => return Err(err()),
                    };
                }
                m
            };
            if let Some(digits) = ops[1].strip_prefix('#') {
                let value = arm_value(digits, labels)? as u32;
                0x0320_F000
                    | (r_bit << 22)
                    | (mask << 16)
                    | arm_rotated_imm(value).ok_or_else(&err)?
            } else {
                0x0120_F000 | (r_bit << 22) | (mask << 16) | reg(1)?
            }
        }
        "SWP" | "SWPB" => {
            if ops.len() != 3 {
                return Err(err());
            }
            let rd = reg(0)?;
            let rm = reg(1)?;
            let (parsed, consumed) = arm_parse_mem(ops, 2, labels, base)?;
            if consumed != 1
                || !parsed.pre
                || parsed.wb
                || parsed.rm.is_some()
                || parsed.offset != 0
            {
                return Err(err());
            }
            0x0100_0090 | (((base == "SWPB") as u32) << 22) | (parsed.rn << 16) | (rd << 12) | rm
        }
        "SWI" | "SVC" => {
            if ops.len() != 1 {
                return Err(err());
            }
            0x0F00_0000 | ((val(0)? as u32) & 0xFF_FFFF)
        }
        _ => return Err(arm_bad(base)),
    };
    Ok(((word & 0x0FFF_FFFF) | (cond << 28)).to_le_bytes().to_vec())
}

struct AParsed {
    label: Option<alloc::string::String>,
    mnemonic: alloc::string::String,
    base: alloc::string::String,
    cond: u32,
    s_flag: bool,
    ops: alloc::vec::Vec<alloc::string::String>,
    directive: Option<u32>, // DB=1, DW=2, DD=4 bytes per operand
}

/// Assembles the classic ARM subset (Intel-free, ARM syntax) at `base`.
/// Pass 1 sizes instructions with dummy label resolution to the pc.
pub fn assemble_arm(
    lines: &[alloc::string::String],
    base: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    fn normalize(token: &str) -> alloc::string::String {
        token
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<alloc::string::String>()
            .to_ascii_uppercase()
    }

    let mut parsed: Vec<AParsed> = Vec::new();
    for line in lines {
        let without_comment = line.split(';').next().unwrap_or("");
        let trimmed = without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (label, rest) = match trimmed.split_once(':') {
            Some((candidate, rest))
                if !candidate.trim().is_empty()
                    && candidate
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !candidate.contains('[') =>
            {
                (Some(normalize(candidate)), rest.trim())
            }
            _ => (None, trimmed),
        };
        if rest.is_empty() {
            parsed.push(AParsed {
                label,
                mnemonic: String::new(),
                base: String::new(),
                cond: 0xE,
                s_flag: false,
                ops: Vec::new(),
                directive: None,
            });
            continue;
        }
        let first_word = rest.split_whitespace().next().unwrap_or("");
        let upper_first = first_word.to_ascii_uppercase();
        if matches!(upper_first.as_str(), "DB" | "DW" | "DD") {
            let size = match upper_first.as_str() {
                "DB" => 1,
                "DW" => 2,
                _ => 4,
            };
            let operand_text = &rest[first_word.len()..];
            let ops = if operand_text.trim().is_empty() {
                Vec::new()
            } else {
                a_split_top(&normalize(operand_text))
            };
            parsed.push(AParsed {
                label,
                mnemonic: upper_first,
                base: String::new(),
                cond: 0xE,
                s_flag: false,
                ops,
                directive: Some(size),
            });
            continue;
        }
        let (base_name, cond, s_flag, operand_text) =
            if let Some(sp) = arm_split_mnemonic(&upper_first) {
                (sp.0, sp.1, sp.2, normalize(&rest[first_word.len()..]))
            } else if let Some((b, c, s, len)) = arm_split_compact(&normalize(rest)) {
                let compact = normalize(rest);
                (b, c, s, compact[len..].to_string())
            } else {
                let end = rest
                    .find(|ch: char| !ch.is_ascii_alphabetic())
                    .unwrap_or(rest.len());
                let shown = if end == 0 { rest } else { &rest[..end] };
                return Err(format!("bad operands for {}", shown.to_ascii_uppercase()));
            };
        let ops = if operand_text.is_empty() {
            Vec::new()
        } else {
            let trimmed = operand_text.strip_prefix(',').unwrap_or(&operand_text);
            if trimmed.is_empty() {
                Vec::new()
            } else {
                a_split_top(trimmed)
            }
        };
        parsed.push(AParsed {
            label,
            mnemonic: upper_first,
            base: base_name,
            cond,
            s_flag,
            ops,
            directive: None,
        });
    }

    let mut labels: BTreeMap<String, u32> = BTreeMap::new();
    let mut pc = base as u32;
    for line in &parsed {
        if let Some(label) = &line.label {
            if labels.insert(label.clone(), pc).is_some() {
                return Err(format!("duplicate label {label}"));
            }
        }
        if let Some(size) = line.directive {
            pc += size * line.ops.len() as u32;
        } else if !line.mnemonic.is_empty() {
            let n = arm_encode_sized(&line.base, line.cond, line.s_flag, &line.ops, pc)?;
            pc = pc.wrapping_add(n as u32);
        }
    }

    let mut out: Vec<u8> = Vec::new();
    let mut pc = base as u32;
    for line in &parsed {
        if let Some(size) = line.directive {
            for op in &line.ops {
                let value = arm_value(op, &labels)? as u64;
                out.extend_from_slice(&(value as u32).to_le_bytes()[..size as usize]);
                pc += size;
            }
        } else if !line.mnemonic.is_empty() {
            let encoded = arm_encode(&line.base, line.cond, line.s_flag, &line.ops, &labels, pc)?;
            pc = pc.wrapping_add(encoded.len() as u32);
            out.extend_from_slice(&encoded);
        }
    }
    Ok(out)
}

/// No-whitespace fallback for lines like `MOVR0,#5`: finds the
/// longest known mnemonic (base + optional cond + optional S) that
/// prefixes the compacted line and leaves a plausible operand start.
/// Returns (base, cond, s_flag, prefix length in bytes).
fn arm_split_compact(compact: &str) -> Option<(alloc::string::String, u32, bool, usize)> {
    let mut candidates: alloc::vec::Vec<(alloc::string::String, u32, bool, alloc::string::String)> =
        alloc::vec::Vec::new();
    for b in ARM_BASES {
        candidates.push(((*b).to_string(), 0xE, false, (*b).to_string()));
        candidates.push(((*b).to_string(), 0xE, true, alloc::format!("{b}S")));
        for (cname, code) in ARM_CONDS {
            candidates.push(((*b).to_string(), *code, false, alloc::format!("{b}{cname}")));
            candidates.push(((*b).to_string(), *code, true, alloc::format!("{b}{cname}S")));
        }
    }
    candidates.sort_by_key(|c| core::cmp::Reverse(c.3.len()));
    for (base, cond, s_flag, text) in candidates {
        if let Some(rest) = compact.strip_prefix(&text) {
            if rest.is_empty() {
                return Some((base, cond, s_flag, text.len()));
            }
            let first = rest.chars().next().unwrap();
            let operand_start = first.is_ascii_digit()
                || matches!(first, '#' | '[' | '{' | '$' | '-' | '+' | '_')
                || rest.starts_with("R0")
                || ["SP", "LR", "PC", "FP"].iter().any(|r| rest.starts_with(r))
                || (matches!(base.as_str(), "B" | "BL" | "BX" | "BLX")
                    && first.is_ascii_alphabetic());
            if operand_start {
                return Some((base, cond, s_flag, text.len()));
            }
        }
    }
    None
}

/// Sizes one instruction in pass 1 by encoding with every label
/// resolving to the current pc (range checks that depend on real
/// distances are re-validated in pass 2).
fn arm_encode_sized(
    base: &str,
    cond: u32,
    s_flag: bool,
    ops: &[alloc::string::String],
    pc: u32,
) -> Result<usize, alloc::string::String> {
    let mut labels: alloc::collections::BTreeMap<alloc::string::String, u32> =
        alloc::collections::BTreeMap::new();
    // Pre-seed every label-looking operand so resolution succeeds.
    for op in ops {
        for token in op.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            if !token.is_empty() && !token.starts_with('#') {
                labels.insert(token.to_string(), pc);
            }
        }
    }
    let encoded = arm_encode(base, cond, s_flag, ops, &labels, pc)?;
    Ok(encoded.len())
}

// ---- AArch64 assembler (subset, for native ASM blocks) ----
//
// Covers the instruction shapes typical in handwritten ASM snippets:
// MOV/MOVZ/MOVK/MOVN, ADD/SUB/ADC/SBC/AND/ORR/EOR (imm + shifted
// reg), CMP/CMN/TST, MUL/MADD/MSUB, LDR/STR (unsigned imm, unscaled,
// pre/post-index, register offset, literal), LDRSB/LDRSH/LDRSW,
// ADR/ADRP, B/BL/B.cond/CBZ/CBNZ, BR/BLR/RET, CLZ/REV/RBIT, SVC,
// NOP, DB/DW/DD. Sizing is stable: MOV imm64 always emits
// MOVZ+MOVK*3 (MOVK*1 for W), ADR always ADRP+ADD.

const A64_BASES: &[&str] = &[
    "MOV", "MOVZ", "MOVK", "MOVN", "ADD", "SUB", "ADC", "SBC", "AND", "ORR", "EOR", "CMP", "CMN",
    "TST", "MUL", "MADD", "MSUB", "LDR", "STR", "LDRB", "STRB", "LDRH", "STRH", "LDRSB", "LDRSH",
    "LDRSW", "B", "BL", "BR", "BLR", "RET", "CBZ", "CBNZ", "ADR", "ADRP", "CLZ", "REV", "RBIT",
    "SVC", "NOP",
];

fn a64_reg(token: &str) -> Option<u32> {
    match token {
        "SP" | "WSP" | "XZR" | "WZR" => Some(31),
        "FP" => Some(29),
        "LR" => Some(30),
        _ => {
            let rest = token
                .strip_prefix('X')
                .or_else(|| token.strip_prefix('W'))?;
            if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            match rest.parse::<u32>() {
                Ok(n) if n <= 30 => Some(n),
                _ => None,
            }
        }
    }
}

fn a64_is_wide(token: &str) -> bool {
    token.starts_with('X') || matches!(token, "SP" | "XZR" | "FP" | "LR")
}

fn a64_bitmask_decode(n: u32, immr: u32, imms: u32, size: u32) -> Option<u64> {
    let x = (n << 6) | (!imms & 0x3F);
    if x == 0 {
        return None;
    }
    let len = 31 - x.leading_zeros() as i32;
    if len < 1 {
        return None;
    }
    let esize = 1u32 << len;
    if esize > size {
        return None;
    }
    let levels = esize - 1;
    let s = imms & levels;
    let r = immr & levels;
    let welem: u64 = (((1u128 << (s + 1)) - 1) & ((1u128 << esize) - 1)) as u64;
    let mask: u64 = if esize == 64 {
        u64::MAX
    } else {
        (1u64 << esize) - 1
    };
    let elem = if r == 0 {
        welem & mask
    } else {
        ((welem >> r) | (welem << (esize - r))) & mask
    };
    let mut out = 0u64;
    let mut shift = 0;
    while shift < size {
        out |= elem << shift;
        shift += esize;
    }
    Some(out)
}

fn a64_encode_bitmask(value: u64, size: u32) -> Option<u32> {
    // Brute-force search preferring larger element sizes.
    for esize_log in [6i32, 5, 4, 3, 2, 1].iter() {
        let esize = 1u32 << *esize_log;
        if esize > size {
            continue;
        }
        for n in [0u32, 1] {
            for immr in 0..64u32 {
                for imms in 0..64u32 {
                    if let Some(v) = a64_bitmask_decode(n, immr, imms, size) {
                        if v == value {
                            return Some((n << 22) | (immr << 16) | (imms << 10));
                        }
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
enum A64Mem {
    Unsigned {
        rn: u32,
        offset: i64,
    },
    Unscaled {
        rn: u32,
        offset: i64,
        idx: u32,
    }, // idx: 0 unscaled, 1 post, 3 pre
    RegOffset {
        rn: u32,
        rm: u32,
        option: u32,
        s: u32,
    },
    Literal {
        target: i64,
    },
}

struct A64Parsed {
    label: Option<alloc::string::String>,
    base: alloc::string::String,
    cond: u32,
    s_flag: bool,
    ops: alloc::vec::Vec<alloc::string::String>,
    directive: Option<u32>,
    mnemonic: alloc::string::String,
}

fn a64_split_mnemonic(token: &str) -> Option<(alloc::string::String, u32, bool)> {
    if let Some(cond_name) = token.strip_prefix("B.") {
        let cond = arm_cond_code(cond_name)?;
        return Some(("B.cond".to_string(), cond, false));
    }
    if A64_BASES.contains(&token) {
        return Some((token.to_string(), 0xE, false));
    }
    if let Some(rest) = token.strip_suffix('S') {
        if A64_BASES.contains(&rest) {
            return Some((rest.to_string(), 0xE, true));
        }
    }
    None
}

fn a64_parse_shift(
    text: &str,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
) -> Result<(u32, u32), alloc::string::String> {
    // Returns (shift_type, amount) for LSL/LSR/ASR/ROR #imm operands.
    for (name, typ) in [("LSL", 0u32), ("LSR", 1), ("ASR", 2), ("ROR", 3)] {
        if let Some(rest) = text.strip_prefix(name) {
            let digits = rest.strip_prefix('#').ok_or_else(|| a64_bad(text))?;
            let amount = arm_value(digits, labels)?;
            if !(0..=63).contains(&amount) {
                return Err(a64_bad(text));
            }
            return Ok((typ, amount as u32));
        }
    }
    Err(a64_bad(text))
}

fn a64_bad(mnemonic: &str) -> alloc::string::String {
    alloc::format!("bad operands for {mnemonic}")
}

fn a64_parse_mem(
    ops: &[alloc::string::String],
    idx: usize,
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
    mnemonic: &str,
    scale: u32,
) -> Result<(A64Mem, usize), alloc::string::String> {
    let err = || a64_bad(mnemonic);
    let first = ops.get(idx).ok_or_else(err)?.clone();
    if !first.starts_with('[') {
        // Literal form: bare label/number operand.
        let target = arm_value(&first, labels)?;
        return Ok((A64Mem::Literal { target }, 1));
    }
    let (inner, trailing) = {
        let close = first.find(']').ok_or_else(err)?;
        (first[1..close].to_string(), first[close + 1..].to_string())
    };
    let parts = a_split_top(&inner);
    let rn = a64_reg(&parts[0]).ok_or_else(err)?;
    let post = ops.len() > idx + 1;
    if post {
        // [Rn], #imm  (post-indexed, unscaled form)
        let off_text = &ops[idx + 1];
        let digits = off_text.strip_prefix('#').ok_or_else(err)?;
        let offset = arm_value(digits, labels)?;
        if !(-256..=255).contains(&offset) {
            return Err(err());
        }
        return Ok((A64Mem::Unscaled { rn, offset, idx: 1 }, 2));
    }
    let wb = trailing == "!";
    if !trailing.is_empty() && !wb {
        return Err(err());
    }
    if parts.len() == 1 {
        return Ok((A64Mem::Unsigned { rn, offset: 0 }, 1));
    }
    let off_text = &parts[1];
    if let Some(digits) = off_text.strip_prefix('#') {
        let offset = arm_value(digits, labels)?;
        if wb {
            if !(-256..=255).contains(&offset) {
                return Err(err());
            }
            return Ok((A64Mem::Unscaled { rn, offset, idx: 3 }, 1));
        }
        if offset < 0 {
            if !(-256..=255).contains(&offset) {
                return Err(err());
            }
            return Ok((A64Mem::Unscaled { rn, offset, idx: 0 }, 1));
        }
        return Ok((A64Mem::Unsigned { rn, offset }, 1));
    }
    // Register offset: [Rn, Rm] or [Rn, Rm, LSL #amount] where the
    // amount is 0 or the access-size log2 (the S bit). Extend forms
    // are not in the subset.
    if off_text.starts_with('-') {
        return Err(err());
    }
    let rm_token = off_text.strip_prefix('+').unwrap_or(off_text);
    let rm = a64_reg(rm_token).ok_or_else(err)?;
    let option = 3u32; // UXTX / LSL
    let mut s = 0u32;
    if parts.len() > 2 {
        let shift_text = &parts[2];
        if let Some(rest) = shift_text.strip_prefix("LSL") {
            let amount = if rest.is_empty() {
                0
            } else {
                let digits = rest.strip_prefix('#').ok_or_else(err)?;
                arm_value(digits, labels)?
            };
            if amount == 0 {
                s = 0;
            } else if amount == scale as i64 {
                s = 1;
            } else {
                return Err(err());
            }
        } else {
            return Err(err());
        }
    }
    if wb {
        return Err(err());
    }
    Ok((A64Mem::RegOffset { rn, rm, option, s }, 1))
}

fn a64_encode(
    base: &str,
    cond: u32,
    s_flag: bool,
    ops: &[alloc::string::String],
    labels: &alloc::collections::BTreeMap<alloc::string::String, u32>,
    pc: u32,
) -> Result<alloc::vec::Vec<u32>, alloc::string::String> {
    let err = || a64_bad(base);
    let reg = |i: usize| -> Result<u32, alloc::string::String> {
        ops.get(i).and_then(|t| a64_reg(t)).ok_or_else(&err)
    };
    let reg_wide = |i: usize| -> bool { ops.get(i).is_some_and(|t| a64_is_wide(t)) };
    let val = |i: usize| -> Result<i64, alloc::string::String> {
        let text = ops.get(i).ok_or_else(&err)?;
        let digits = text.strip_prefix('#').unwrap_or(text);
        arm_value(digits, labels)
    };
    let mut words: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
    match base {
        "NOP" => {
            if !ops.is_empty() {
                return Err(err());
            }
            words.push(0xD503_201F);
        }
        "RET" => {
            let rn = if ops.is_empty() {
                30
            } else if ops.len() == 1 {
                reg(0)?
            } else {
                return Err(err());
            };
            words.push(0xD65F_0000 | (rn << 5));
        }
        "BR" | "BLR" => {
            if ops.len() != 1 {
                return Err(err());
            }
            let base_word: u32 = if base == "BR" {
                0xD61F_0000
            } else {
                0xD63F_0000
            };
            words.push(base_word | (reg(0)? << 5));
        }
        "B" | "BL" => {
            if ops.len() != 1 {
                return Err(err());
            }
            let delta = val(0)? - pc as i64;
            if delta % 4 != 0 || !(-(1i64 << 27)..(1i64 << 27)).contains(&delta) {
                return Err(err());
            }
            let base_word: u32 = if base == "B" {
                0x1400_0000
            } else {
                0x9400_0000
            };
            words.push(base_word | ((delta >> 2) as u32 & 0x3FF_FFFF));
        }
        "B.cond" => {
            if ops.len() != 1 {
                return Err(err());
            }
            let delta = val(0)? - pc as i64;
            if delta % 4 != 0 || !(-(1i64 << 20)..(1i64 << 20)).contains(&delta) {
                return Err(err());
            }
            words.push(0x5400_0000 | (((delta >> 2) as u32 & 0x7FFFF) << 5) | cond);
        }
        "CBZ" | "CBNZ" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let delta = val(1)? - pc as i64;
            if delta % 4 != 0 || !(-(1i64 << 20)..(1i64 << 20)).contains(&delta) {
                return Err(err());
            }
            let wide = reg_wide(0);
            let base_word: u32 = match (wide, base) {
                (true, "CBZ") => 0xB400_0000,
                (true, _) => 0xB500_0000,
                (false, "CBZ") => 0x3400_0000,
                _ => 0x3500_0000,
            };
            words.push(base_word | (((delta >> 2) as u32 & 0x7FFFF) << 5) | reg(0)?);
        }
        "ADR" | "ADRP" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let target = val(1)? as u64;
            let page_delta = ((target & !0xFFF) as i64) - ((pc as u64 & !0xFFF) as i64);
            let page = page_delta >> 12;
            if !(-(1i64 << 20)..(1i64 << 20)).contains(&page) {
                return Err(err());
            }
            let imm21 = page as u32 & 0x1F_FFFF;
            words.push(
                0x9000_0000 | (((imm21 >> 2) & 0x3) << 29) | (((imm21 >> 2) & 0x7FFFF) << 5) | rd,
            );
            if base == "ADR" {
                let low = (target & 0xFFF) as u32;
                words.push(0x9100_0000 | (low << 10) | (rd << 5) | rd);
            }
        }
        "MOV" => {
            if ops.len() < 2 {
                return Err(err());
            }
            let rd = reg(0)?;
            let wide = reg_wide(0);
            if let Some(rm) = ops.get(1).and_then(|t| a64_reg(t)) {
                if ops.len() != 2 {
                    return Err(err());
                }
                // MOV (register) = ORR Rd, XZR, Rm
                let base_word: u32 = if wide { 0xAA00_0000 } else { 0x2A00_0000 };
                words.push(base_word | (rm << 16) | (31 << 5) | rd);
            } else {
                let value = val(1)? as u64;
                let value = if wide { value } else { value & 0xFFFF_FFFF };
                let chunks = if wide { 4 } else { 2 };
                for chunk in 0..chunks {
                    let imm16 = ((value >> (16 * chunk)) & 0xFFFF) as u32;
                    let base_word: u32 = match (wide, chunk) {
                        (true, 0) => 0xD280_0000,
                        (true, _) => 0xF280_0000,
                        (false, 0) => 0x5280_0000,
                        _ => 0x7280_0000,
                    };
                    words.push(base_word | ((chunk as u32) << 21) | (imm16 << 5) | rd);
                }
            }
        }
        "MOVZ" | "MOVK" | "MOVN" => {
            if ops.len() != 2 && ops.len() != 3 {
                return Err(err());
            }
            let rd = reg(0)?;
            let wide = reg_wide(0);
            let imm16 = (val(1)? & 0xFFFF) as u32;
            let mut hw = 0u32;
            if ops.len() == 3 {
                let shift_text = &ops[2];
                let (typ, amount) = a64_parse_shift(shift_text, labels)?;
                if typ != 0 || amount % 16 != 0 || amount > if wide { 48 } else { 16 } {
                    return Err(err());
                }
                hw = amount / 16;
            }
            let base_word: u32 = match (base, wide) {
                ("MOVZ", true) => 0xD280_0000,
                ("MOVZ", false) => 0x5280_0000,
                ("MOVK", true) => 0xF280_0000,
                ("MOVK", false) => 0x7280_0000,
                (_, true) => 0x9280_0000,
                _ => 0x1280_0000,
            };
            words.push(base_word | (hw << 21) | (imm16 << 5) | rd);
        }
        "ADD" | "SUB" | "ADC" | "SBC" | "AND" | "ORR" | "EOR" | "CMP" | "CMN" | "TST" => {
            let is_test = matches!(base, "CMP" | "CMN" | "TST");
            let (rd, rn, op_idx) = if is_test {
                (
                    31u32,
                    if ops.is_empty() {
                        return Err(err());
                    } else {
                        reg(0)?
                    },
                    1usize,
                )
            } else {
                if ops.len() < 3 {
                    return Err(err());
                }
                (reg(0)?, reg(1)?, 2usize)
            };
            let wide = reg_wide(0);
            let size_bits: u32 = if wide { 1 << 31 } else { 0 };
            let op_name = match base {
                "CMP" => "SUB",
                "CMN" => "ADD",
                "TST" => "AND",
                other => other,
            };
            let s_bit = s_flag || is_test;
            let op2_text = ops.get(op_idx).ok_or_else(&err)?.clone();
            if let Some(digits) = op2_text.strip_prefix('#') {
                let value = arm_value(digits, labels)?;
                match op_name {
                    "ADD" | "SUB" => {
                        // Optional ,LSL #12 as next operand.
                        let (imm12, sh) = if ops.len() > op_idx + 1 {
                            let (typ, amount) = a64_parse_shift(&ops[op_idx + 1], labels)?;
                            if typ != 0 || amount != 12 {
                                return Err(err());
                            }
                            if value < 0 || value & 0xFFF != 0 || (value >> 12) > 0xFFF {
                                return Err(err());
                            }
                            ((value >> 12) as u32, 1u32)
                        } else {
                            if !(0..=0xFFF).contains(&value) {
                                return Err(err());
                            }
                            (value as u32, 0u32)
                        };
                        let base_word: u32 = match (op_name, wide, s_bit) {
                            ("ADD", true, true) => 0xB100_0000,
                            ("ADD", true, false) => 0x9100_0000,
                            ("ADD", false, true) => 0x3100_0000,
                            ("ADD", false, false) => 0x1100_0000,
                            ("SUB", true, true) => 0xF100_0000,
                            ("SUB", true, false) => 0xD100_0000,
                            ("SUB", false, true) => 0x7100_0000,
                            _ => 0x5100_0000,
                        };
                        words.push(base_word | (sh << 22) | (imm12 << 10) | (rn << 5) | rd);
                    }
                    "ADC" | "SBC" => return Err(err()),
                    _ => {
                        let size = if wide { 64 } else { 32 };
                        let enc = a64_encode_bitmask(
                            value as u64 & if wide { u64::MAX } else { 0xFFFF_FFFF },
                            size,
                        )
                        .ok_or_else(&err)?;
                        let base_word: u32 = match (op_name, wide, s_bit) {
                            ("AND", true, true) => 0xF200_0000,
                            ("AND", true, false) => 0x9200_0000,
                            ("AND", false, true) => 0x7200_0000,
                            ("AND", false, false) => 0x1200_0000,
                            ("ORR", true, _) => 0xB200_0000,
                            ("ORR", false, _) => 0x3200_0000,
                            ("EOR", true, _) => 0xD200_0000,
                            ("EOR", false, _) => 0x5200_0000,
                            _ => 0x9200_0000,
                        };
                        words.push(base_word | enc | (rn << 5) | rd);
                    }
                }
            } else {
                let rm = a64_reg(&op2_text).ok_or_else(&err)?;
                let (shift_type, shift_amt) = if ops.len() > op_idx + 1 {
                    a64_parse_shift(&ops[op_idx + 1], labels)?
                } else {
                    (0, 0)
                };
                if shift_amt > if wide { 63 } else { 31 } {
                    return Err(err());
                }
                let base_word: u32 = match (op_name, wide, s_bit) {
                    ("ADD", true, true) => 0xAB00_0000,
                    ("ADD", true, false) => 0x8B00_0000,
                    ("ADD", false, true) => 0x2B00_0000,
                    ("ADD", false, false) => 0x0B00_0000,
                    ("SUB", true, true) => 0xEB00_0000,
                    ("SUB", true, false) => 0xCB00_0000,
                    ("SUB", false, true) => 0x6B00_0000,
                    ("SUB", false, false) => 0x4B00_0000,
                    ("ADC", true, _) => 0x9A00_0000,
                    ("ADC", false, _) => 0x1A00_0000,
                    ("SBC", true, _) => 0xDA00_0000,
                    ("SBC", false, _) => 0x5A00_0000,
                    ("AND", true, true) => 0xEA00_0000,
                    ("AND", true, false) => 0x8A00_0000,
                    ("AND", false, true) => 0x6A00_0000,
                    ("AND", false, false) => 0x0A00_0000,
                    ("ORR", true, _) => 0xAA00_0000,
                    ("ORR", false, _) => 0x2A00_0000,
                    ("EOR", true, _) => 0xCA00_0000,
                    ("EOR", false, _) => 0x4A00_0000,
                    _ => 0x4A00_0000,
                };
                let _ = size_bits;
                words.push(
                    base_word
                        | (rm << 16)
                        | (shift_type << 22)
                        | (shift_amt << 10)
                        | (rn << 5)
                        | rd,
                );
            }
        }
        "MUL" | "MADD" | "MSUB" => {
            if ops.len() < 3 || ops.len() > 4 {
                return Err(err());
            }
            let rd = reg(0)?;
            let rn = reg(1)?;
            let rm = reg(2)?;
            let ra = if base == "MUL" {
                if ops.len() != 3 {
                    return Err(err());
                }
                31
            } else {
                if ops.len() != 4 {
                    return Err(err());
                }
                reg(3)?
            };
            let base_word: u32 = if base == "MSUB" {
                0x1B80_0000
            } else {
                0x1B00_0000
            };
            words.push(base_word | (rm << 16) | (ra << 12) | (rn << 5) | rd);
        }
        "CLZ" | "REV" | "RBIT" => {
            if ops.len() != 2 {
                return Err(err());
            }
            let wide = reg_wide(0);
            let base_word: u32 = match (base, wide) {
                ("CLZ", true) => 0xDAC0_1000,
                ("CLZ", false) => 0x5AC0_1000,
                ("REV", true) => 0xDAC0_0C00,
                ("REV", false) => 0x5AC0_0800,
                ("RBIT", true) => 0xDAC0_0000,
                _ => 0x5AC0_0000,
            };
            words.push(base_word | (reg(1)? << 5) | reg(0)?);
        }
        "LDR" | "STR" | "LDRB" | "STRB" | "LDRH" | "STRH" | "LDRSB" | "LDRSH" | "LDRSW" => {
            if ops.len() < 2 {
                return Err(err());
            }
            let rt = reg(0)?;
            let wide = reg_wide(0);
            let load = base.starts_with("LDR");
            // (size, opc) per mnemonic: size bits31-30, opc bits23-22.
            let (size, opc): (u32, u32) = match base {
                "STRB" => (0, 0),
                "LDRB" => (0, 1),
                "LDRSB" => (0, if wide { 2 } else { 3 }),
                "STRH" => (1, 0),
                "LDRH" => (1, 1),
                "LDRSH" => (1, if wide { 2 } else { 3 }),
                "STR" => (if wide { 3 } else { 2 }, 0),
                "LDR" => (if wide { 3 } else { 2 }, 1),
                _ => (2, 2), // LDRSW
            };
            let scale = size;
            let (mem, consumed) = a64_parse_mem(ops, 1, labels, base, scale)?;
            if consumed != ops.len() - 1 {
                return Err(err());
            }
            let unsigned_base: u32 = (size << 30) | 0x3900_0000 | (opc << 22);
            let word = match mem {
                A64Mem::Unsigned { .. } | A64Mem::Unscaled { .. } if base == "LDRSW" => {
                    return Err(err())
                }
                A64Mem::Unsigned { rn, offset } => {
                    if offset < 0 || offset % (1i64 << scale) != 0 || (offset >> scale) > 0xFFF {
                        return Err(err());
                    }
                    unsigned_base | (((offset >> scale) as u32) << 10) | (rn << 5) | rt
                }
                A64Mem::Unscaled { rn, offset, idx } => {
                    let base_word: u32 = (size << 30) | 0x3800_0000 | (opc << 22);
                    base_word | ((offset as u32 & 0x1FF) << 12) | (idx << 10) | (rn << 5) | rt
                }
                A64Mem::RegOffset { rn, rm, option, s } => {
                    let base_word: u32 = (size << 30) | 0x3820_0000 | (opc << 22);
                    base_word | (rm << 16) | (option << 13) | (s << 12) | (rn << 5) | rt
                }
                A64Mem::Literal { target } => {
                    if !load && base != "LDR" {
                        return Err(err());
                    }
                    let delta = target - pc as i64;
                    if delta % 4 != 0 || !(-(1i64 << 20)..(1i64 << 20)).contains(&(delta >> 2)) {
                        return Err(err());
                    }
                    let lit_base: u32 = match (base, wide) {
                        ("LDR", true) => 0x5800_0000,
                        ("LDR", false) => 0x1800_0000,
                        ("LDRSW", _) => 0x9800_0000,
                        _ => return Err(err()),
                    };
                    lit_base | (((delta >> 2) as u32 & 0x7FFFF) << 5) | rt
                }
            };
            let _ = load;
            words.push(word);
        }
        "SVC" => {
            if ops.len() != 1 {
                return Err(err());
            }
            words.push(0xD400_0001 | (((val(0)? as u32) & 0xFFFF) << 5));
        }
        _ => return Err(err()),
    }
    Ok(words)
}

/// Assembles the AArch64 subset at `base` (see module notes above).
/// Pass 1 sizes with dummy label resolution to the current pc; all
/// instruction sizes are value-stable by construction.
pub fn assemble_aarch64(
    lines: &[alloc::string::String],
    base: u16,
) -> Result<alloc::vec::Vec<u8>, alloc::string::String> {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec::Vec;

    fn normalize(token: &str) -> alloc::string::String {
        token
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<alloc::string::String>()
            .to_ascii_uppercase()
    }

    let mut parsed: Vec<A64Parsed> = Vec::new();
    for line in lines {
        let without_comment = line.split(';').next().unwrap_or("");
        let trimmed = without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (label, rest) = match trimmed.split_once(':') {
            Some((candidate, rest))
                if !candidate.trim().is_empty()
                    && candidate
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !candidate.contains('[') =>
            {
                (Some(normalize(candidate)), rest.trim())
            }
            _ => (None, trimmed),
        };
        if rest.is_empty() {
            parsed.push(A64Parsed {
                label,
                base: String::new(),
                cond: 0xE,
                s_flag: false,
                ops: Vec::new(),
                directive: None,
                mnemonic: String::new(),
            });
            continue;
        }
        let first_word = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(first_word.as_str(), "DB" | "DW" | "DD") {
            let size = match first_word.as_str() {
                "DB" => 1,
                "DW" => 2,
                _ => 4,
            };
            let operand_text = &rest[first_word.len()..];
            let ops = if operand_text.trim().is_empty() {
                Vec::new()
            } else {
                a_split_top(&normalize(operand_text))
            };
            parsed.push(A64Parsed {
                label,
                base: String::new(),
                cond: 0xE,
                s_flag: false,
                ops,
                directive: Some(size),
                mnemonic: first_word,
            });
            continue;
        }
        let split = a64_split_mnemonic(&first_word);
        let Some((base_name, cond, s_flag)) = split else {
            return Err(format!("bad operands for {first_word}"));
        };
        let operand_text = normalize(&rest[first_word.len()..]);
        let ops = if operand_text.is_empty() {
            Vec::new()
        } else {
            let trimmed = operand_text.strip_prefix(',').unwrap_or(&operand_text);
            if trimmed.is_empty() {
                Vec::new()
            } else {
                a_split_top(trimmed)
            }
        };
        parsed.push(A64Parsed {
            label,
            base: base_name,
            cond,
            s_flag,
            ops,
            directive: None,
            mnemonic: first_word,
        });
    }

    let mut labels: BTreeMap<String, u32> = BTreeMap::new();
    let mut pc = base as u32;
    for line in &parsed {
        if let Some(label) = &line.label {
            if labels.insert(label.clone(), pc).is_some() {
                return Err(format!("duplicate label {label}"));
            }
        }
        if let Some(size) = line.directive {
            pc += size * line.ops.len() as u32;
        } else if !line.mnemonic.is_empty() {
            let mut sized = labels.clone();
            for op in &line.ops {
                for token in op.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                    if !token.is_empty() && !token.starts_with('#') {
                        sized.insert(token.to_string(), pc);
                    }
                }
            }
            let encoded = a64_encode(&line.base, line.cond, line.s_flag, &line.ops, &sized, pc)?;
            pc = pc.wrapping_add(4 * encoded.len() as u32);
        }
    }

    let mut out: Vec<u8> = Vec::new();
    let mut pc = base as u32;
    for line in &parsed {
        if let Some(size) = line.directive {
            for op in &line.ops {
                let value = arm_value(op, &labels)? as u64;
                out.extend_from_slice(&(value as u32).to_le_bytes()[..size as usize]);
                pc += size;
            }
        } else if !line.mnemonic.is_empty() {
            let encoded = a64_encode(&line.base, line.cond, line.s_flag, &line.ops, &labels, pc)?;
            pc = pc.wrapping_add(4 * encoded.len() as u32);
            for word in encoded {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "std"))]
    use alloc::{vec, vec::Vec};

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

    fn z80_machine(program: &[u8]) -> Z80 {
        let mut cpu = Z80::new();
        cpu.load_bytes(0x0200, program);
        cpu.set_pc(0x0200);
        cpu
    }

    #[test]
    fn z80_ld_store_and_halt() {
        // LD A,65; LD ($1000),A; HALT
        let mut cpu = z80_machine(&[0x3E, 65, 0x32, 0x00, 0x10, 0x76]);
        cpu.run(100);
        assert_eq!(cpu.read(0x1000), 65);
        assert_eq!(cpu.a, 65);
        assert!(cpu.is_halted());
    }

    #[test]
    fn z80_djnz_loop() {
        // LD B,5; XOR A; loop: ADD A,B... use simpler count: LD B,3; LD A,0;
        // loop: INC A; DJNZ loop; HALT  (A ends at 3)
        let mut cpu = z80_machine(&[0x06, 0x03, 0x3E, 0x00, 0x3C, 0x10, 0xFD, 0x76]);
        cpu.run(100);
        assert_eq!(cpu.a, 3);
        assert_eq!(cpu.b, 0);
    }

    #[test]
    fn z80_assembler_encodings() {
        let bytes = assemble_z80(
            &[
                "LD A,65".to_string(),
                "LD ($1000),A".to_string(),
                "LD HL,0x2000".to_string(),
                "LD (HL),A".to_string(),
                "RET".to_string(),
            ],
            0x8000,
        )
        .unwrap();
        assert_eq!(
            bytes,
            vec![0x3E, 65, 0x32, 0x00, 0x10, 0x21, 0x00, 0x20, 0x77, 0xC9]
        );
        let bad = assemble_z80(&["FOO".to_string()], 0x8000).unwrap_err();
        assert!(bad.contains("bad operands for FOO"), "{bad}");
    }

    #[test]
    fn x86_mov_add_store() {
        // MOV AX,5; MOV BX,3; ADD AX,BX; MOV [0x1000],AX; HLT
        let lines: Vec<String> = [
            "MOV AX,5",
            "MOV BX,3",
            "ADD AX,BX",
            "MOV [0x1000],AX",
            "HLT",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let bytes = assemble_8086(&lines, 0x0200).unwrap();
        let mut cpu = X86::new();
        cpu.load_bytes(0x0200, &bytes);
        cpu.set_pc(0x0200);
        cpu.run(100);
        assert_eq!(cpu.ax, 8);
        assert_eq!(cpu.read(0x1000), 8);
        assert_eq!(cpu.read(0x1001), 0);
        assert!(cpu.is_halted());
    }

    #[test]
    fn x86_loop_adds() {
        // MOV CX,5; MOV AX,0; loop: ADD AX,1; LOOP loop; HLT
        let lines: Vec<String> = ["MOV CX,5", "MOV AX,0", "loop: ADD AX,1", "LOOP loop", "HLT"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let bytes = assemble_8086(&lines, 0x0200).unwrap();
        let mut cpu = X86::new();
        cpu.load_bytes(0x0200, &bytes);
        cpu.set_pc(0x0200);
        cpu.run(1000);
        assert_eq!(cpu.ax, 5);
        assert_eq!(cpu.cx, 0);
    }

    #[test]
    fn x86_assembler_encodings() {
        let bytes = assemble_8086(
            &["MOV AX,0x1234".to_string(), "MOV [0x1000],AX".to_string()],
            0x8000,
        )
        .unwrap();
        assert_eq!(bytes, vec![0xB8, 0x34, 0x12, 0x89, 0x06, 0x00, 0x10]);
        let bad = assemble_8086(&["FOO".to_string()], 0x8000).unwrap_err();
        assert!(bad.contains("bad operands for FOO"), "{bad}");
    }

    #[test]
    fn arm_assembled_loop_executes() {
        // MOV R0,#0; MOV R1,#5; loop: ADD R0,R0,#1; SUBS R1,R1,#1;
        // BNE loop; MOV PC,LR
        let lines: Vec<String> = [
            "MOV R0,#0",
            "MOV R1,#5",
            "loop: ADD R0,R0,#1",
            "SUBS R1,R1,#1",
            "BNE loop",
            "MOV PC,LR",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let bytes = assemble_arm(&lines, 0x8000).unwrap();
        let mut cpu = Arm::new();
        cpu.load_bytes(0x8000, &bytes);
        cpu.set_pc(0x8000);
        cpu.run(1000);
        assert_eq!(cpu.r[0], 5);
        assert_eq!(cpu.r[1], 0);
        assert!(cpu.is_halted());
    }

    #[test]
    fn arm_conditional_and_flags() {
        // Mirrors the cabinet execution case: result R0 = 7.
        let lines: Vec<String> = [
            "MOV R0,#1",
            "CMP R0,#1",
            "ADDEQ R0,R0,#5",
            "CMP R0,#7",
            "ADDNE R0,R0,#1",
            "MOV PC,LR",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let bytes = assemble_arm(&lines, 0x8000).unwrap();
        let mut cpu = Arm::new();
        cpu.load_bytes(0x8000, &bytes);
        cpu.set_pc(0x8000);
        cpu.run(1000);
        assert_eq!(cpu.r[0], 7);
    }

    #[test]
    fn arm_shift_and_block_transfer() {
        // MOV R1,#5; LSL R0,R1,#2; STMIA R4,{R0,R1}; LDMIA R4,{R2,R3};
        // MOV PC,LR  (R4 = 0 at reset, memory at 0)
        let lines: Vec<String> = [
            "MOV R1,#5",
            "LSL R0,R1,#2",
            "STMIA R4,{R0,R1}",
            "LDMIA R4,{R2,R3}",
            "MOV PC,LR",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let bytes = assemble_arm(&lines, 0x8000).unwrap();
        let mut cpu = Arm::new();
        cpu.load_bytes(0x8000, &bytes);
        cpu.set_pc(0x8000);
        cpu.run(1000);
        assert_eq!(cpu.r[0], 20);
        assert_eq!(cpu.r[2], 20);
        assert_eq!(cpu.r[3], 5);
        assert_eq!(cpu.read(0), 20);
        assert_eq!(cpu.read(4), 5);
    }

    #[test]
    fn arm_assembler_encodings() {
        let word = |text: &str| -> u32 {
            let bytes = assemble_arm(&[text.to_string()], 0x8000).unwrap();
            u32::from_le_bytes(bytes[..4].try_into().unwrap())
        };
        assert_eq!(word("MOV R0,#5"), 0xE3A0_0005);
        assert_eq!(word("MOV PC,LR"), 0xE1A0_F00E);
        assert_eq!(word("CMP R0,#1"), 0xE350_0001);
        assert_eq!(word("ADD R0,R1,R2"), 0xE081_0002);
        assert_eq!(word("MOV R0,#0x1000"), 0xE3A0_0A01);
        assert_eq!(word("BX LR"), 0xE12F_FF1E);
        let bad = assemble_arm(&["FOO R0".to_string()], 0x8000).unwrap_err();
        assert!(bad.contains("bad operands for FOO"), "{bad}");
    }

    #[test]
    fn arm_flags_carry_chain_and_signed_load() {
        let run_lines = |lines: &[&str]| -> Arm {
            let owned: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
            let bytes = assemble_arm(&owned, 0x8000).unwrap();
            let mut cpu = Arm::new();
            cpu.load_bytes(0x8000, &bytes);
            cpu.set_pc(0x8000);
            cpu.run(1000);
            cpu
        };
        // MVN R1,#0; MOV R2,#0; ADDS R3,R1,#1; ADC R0,R2,#0 -> carry makes R0=1.
        let cpu = run_lines(&[
            "MVN R1,#0",
            "MOV R2,#0",
            "ADDS R3,R1,#1",
            "ADC R0,R2,#0",
            "MOV PC,LR",
        ]);
        assert_eq!(cpu.r[0], 1);
        // MOV R1,#0; MOV R0,#0xF0; STRB R0,[R1]; LDRSB R2,[R1]; MOV R0,R2 -> sign-extended.
        let cpu = run_lines(&[
            "MOV R1,#0",
            "MOV R0,#0xF0",
            "STRB R0,[R1]",
            "LDRSB R2,[R1]",
            "MOV R0,R2",
            "MOV PC,LR",
        ]);
        assert_eq!(cpu.r[0], 0xFFFF_FFF0);
        // MOV R0,#1; CMP R0,#1; MRS R0,CPSR -> Z+C set over mode 0x10.
        let cpu = run_lines(&["MOV R0,#1", "CMP R0,#1", "MRS R0,CPSR", "MOV PC,LR"]);
        assert_eq!(cpu.r[0], 0x6000_0010);
    }

    #[test]
    fn z80_assembled_loop_executes() {
        let lines: Vec<String> = [
            "LD A,0",
            "LD (0x1000),A",
            "loop: INC A",
            "LD (0x1000),A",
            "CP 3",
            "JR NZ,loop",
            "RET",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let bytes = assemble_z80(&lines, 0x0200).unwrap();
        let mut cpu = z80_machine(&bytes);
        cpu.run(1000);
        assert_eq!(cpu.read(0x1000), 3);
    }
}
