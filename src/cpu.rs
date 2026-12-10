//! CPU emulation boundary for non-ARM targets.
//!
//! The native compiler emits genuine ARM32/AArch64 machine code; every other
//! CPU is reached only through emulation behind this trait. This module
//! provides the boundary plus MOS 6502, Z80 and 8086 cores (6502 binary
//! arithmetic only: decimal mode executes as binary, matching the integer
//! model elsewhere; 8086 segment physical addresses wrap into the 64 KiB
//! flat memory).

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
