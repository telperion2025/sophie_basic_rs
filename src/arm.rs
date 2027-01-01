// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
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
        output_tracking: None,
        channel_table_offset: None,
        channel_next_offset: 0,
        error_state_offset: None,
        error_handler: None,
        error_handler_prev: None,
        asm_cave_offset: None,
        data_addr_fixups: Vec::new(),
        fp_consts: HashMap::new(),
        fp_temp_cursor: 0,
        float_fns: std::collections::HashSet::new(),
        fn_params: HashMap::new(),
        proc_params: HashMap::new(),
        current_fn_float: false,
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
    is_float: bool, // plain numeric array (f64 elements)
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
    output_tracking: Option<(usize, usize)>, // .data cells: absolute output column, row
    channel_table_offset: Option<usize>, // .data channel table (fd,kind) x16
    channel_next_offset: usize,        // .data offset of next BASIC channel id cell
    error_state_offset: Option<usize>, // .data: ERR, ERL, REPORT$ ptr/len, active flag
    error_handler: Option<Vec<Stmt>>,  // compile-time ON ERROR handler statements
    error_handler_prev: Option<Vec<Stmt>>, // previous handler for RESTORE ERROR
    asm_cave_offset: Option<usize>,    // .data offset of the ASM (P%) cave
    data_addr_fixups: Vec<(usize, usize, bool)>, // (slot data offset, target data offset, as f64)
    fp_consts: HashMap<u64, usize>,    // f64 bits -> .data offset (constant pool)
    fp_temp_cursor: usize,             // next free FP temp register (d8..d15 pool)
    float_fns: std::collections::HashSet<String>, // DEF FN names returning float
    fn_params: HashMap<String, Vec<String>>, // DEF FN name -> param names (bare)
    proc_params: HashMap<String, Vec<String>>, // DEF PROC name -> param names (bare)
    current_fn_float: bool,            // compiling a float-returning FN body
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

    // ---- Floating point helpers (hardware FP on both native
    // targets: AArch64 FP registers, ARMv7ve VFPv4 double regs).
    // FP temps are d8..d15 allocated LIFO via fp_temp_cursor;
    // conversions clobber GP r9-r11 and FP scratch regs from
    // fp_scratches_except (never live temps or the destination).

    fn fp_const_offset(&mut self, value: f64) -> usize {
        let bits = value.to_bits();
        if let Some(offset) = self.fp_consts.get(&bits).copied() {
            return offset;
        }
        while !self.data.len().is_multiple_of(8) {
            self.data.push(0);
        }
        let offset = self.data.len();
        self.data.extend_from_slice(&bits.to_le_bytes());
        self.fp_consts.insert(bits, offset);
        offset
    }

    fn emit_fp_load_const(&mut self, dreg: u32, value: f64) -> Result<()> {
        let offset = self.fp_const_offset(value);
        self.emit_adr(12, offset);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xFD40_0000 | (12 << 5) | dreg,
                format!("ldr d{}, [x12]", dreg),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xED90_0B00 | (12 << 16) | ((dreg & 0xF) << 12) | ((dreg >> 4) << 22),
                format!("vldr d{}, [r12]", dreg),
            ),
        }
        Ok(())
    }

    fn emit_fmov_gp_fp(&mut self, dreg: u32, lo: u32, hi: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9E67_0000 | (lo << 5) | dreg,
                format!("fmov d{}, x{}", dreg, lo),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xEC40_0B10 | (hi << 16) | (lo << 12) | (dreg & 0xF) | ((dreg >> 4) << 5),
                format!("vmov d{}, r{}, r{}", dreg, lo, hi),
            ),
        }
        Ok(())
    }

    fn emit_fmov_fp_gp(&mut self, lo: u32, hi: u32, dreg: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9E66_0000 | (dreg << 5) | lo,
                format!("fmov x{}, d{}", lo, dreg),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xEC50_0B10 | (hi << 16) | (lo << 12) | (dreg & 0xF) | ((dreg >> 4) << 5),
                format!("vmov r{}, r{}, d{}", lo, hi, dreg),
            ),
        }
        Ok(())
    }

    fn emit_fp_binop(&mut self, op: BinOp, rd: u32, rn: u32, rm: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                let base = match op {
                    BinOp::Mul => 0x1E60_0800,
                    BinOp::Div => 0x1E60_1800,
                    BinOp::Add => 0x1E60_2800,
                    BinOp::Sub => 0x1E60_3800,
                    _ => return Err(BasicError::new("ARM compiler: bad FP operator")),
                };
                self.emit_word(
                    base | (rm << 16) | (rn << 5) | rd,
                    format!("f{:?} d{}, d{}, d{}", op, rd, rn, rm),
                );
            }
            ArmMode::Arm32 => {
                let base = match op {
                    BinOp::Mul => 0xEE20_0B00,
                    BinOp::Div => 0xEE80_0B00,
                    BinOp::Add => 0xEE30_0B00,
                    BinOp::Sub => 0xEE30_0B40,
                    _ => return Err(BasicError::new("ARM compiler: bad FP operator")),
                };
                self.emit_word(
                    base | ((rn & 0xF) << 16)
                        | ((rn >> 4) << 7)
                        | ((rd & 0xF) << 12)
                        | ((rd >> 4) << 22)
                        | (rm & 0xF)
                        | ((rm >> 4) << 5),
                    format!("v{:?}.f64 d{}, d{}, d{}", op, rd, rn, rm),
                );
            }
        }
        Ok(())
    }

    /// kind: 0 = negate, 1 = abs, 2 = sqrt.
    fn emit_fp_unary(&mut self, kind: u8, rd: u32, rn: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                let base = match kind {
                    0 => 0x1E61_4000,
                    1 => 0x1E60_C000,
                    _ => 0x1E61_C000,
                };
                let name = ["fneg", "fabs", "fsqrt"][kind as usize];
                self.emit_word(base | (rn << 5) | rd, format!("{} d{}, d{}", name, rd, rn));
            }
            ArmMode::Arm32 => {
                let base = match kind {
                    0 => 0xEEB1_0B40,
                    1 => 0xEEB0_0BC0,
                    _ => 0xEEB1_0BC0,
                };
                let name = ["vneg", "vabs", "vsqrt"][kind as usize];
                self.emit_word(
                    base | (rn & 0xF) | ((rn >> 4) << 5) | ((rd & 0xF) << 12) | ((rd >> 4) << 22),
                    format!("{}.f64 d{}, d{}", name, rd, rn),
                );
            }
        }
        Ok(())
    }

    fn emit_fp_cmp(&mut self, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x1E60_2000 | (rm << 16) | (rn << 5),
                format!("fcmp d{}, d{}", rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xEEB4_0B40
                    | ((rn & 0xF) << 12)
                    | ((rn >> 4) << 22)
                    | (rm & 0xF)
                    | ((rm >> 4) << 5),
                format!("vcmp.f64 d{}, d{}", rn, rm),
            ),
        }
    }

    /// Branches on the FP flags set by the immediately preceding
    /// emit_fp_cmp. On Arm64 FCMP sets NZCV directly; on Arm32 the
    /// flags live in FPSCR (CPSR is not reliably updated), so read
    /// the FPSCR nibble into r12 and branch on GP compares.
    /// Nibble encodings: GT=2, EQ=6, UN=7, LT=8.
    fn emit_fp_bcond(&mut self, op: BinOp, label: usize, branch_if_true: bool) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                let cond = match op {
                    BinOp::Eq => 0,
                    BinOp::Ne => 1,
                    BinOp::Lt => 0xB,
                    BinOp::Le => 0xD,
                    BinOp::Gt => 0xC,
                    BinOp::Ge => 0xA,
                    _ => return Err(BasicError::new("ARM compiler: bad FP comparison")),
                };
                let cond = if branch_if_true { cond } else { cond ^ 1 };
                self.emit_bcond_label(cond, label);
                Ok(())
            }
            ArmMode::Arm32 => {
                self.emit_word(0xEEF1_0A10 | (12 << 12), "vmrs r12, fpscr");
                self.emit_word(
                    0xE1A0_0000 | (28 << 7) | (1 << 5) | (12 << 12) | 12,
                    "lsr r12, r12, #28",
                );
                let cmp_eq = |c: &mut Compiler, nibble: u32| c.emit_cmp_imm(12, nibble);
                match (op, branch_if_true) {
                    (BinOp::Eq, true) | (BinOp::Ne, false) => {
                        cmp_eq(self, 6);
                        self.emit_bcond_label(0, label); // eq
                    }
                    (BinOp::Eq, false) | (BinOp::Ne, true) => {
                        cmp_eq(self, 6);
                        self.emit_bcond_label(1, label); // ne
                    }
                    (BinOp::Lt, true) => {
                        cmp_eq(self, 8);
                        self.emit_bcond_label(0, label);
                    }
                    (BinOp::Lt, false) => {
                        cmp_eq(self, 8);
                        self.emit_bcond_label(1, label);
                    }
                    (BinOp::Gt, true) => {
                        cmp_eq(self, 2);
                        self.emit_bcond_label(0, label);
                    }
                    (BinOp::Gt, false) => {
                        cmp_eq(self, 2);
                        self.emit_bcond_label(1, label);
                    }
                    (BinOp::Le, true) => {
                        cmp_eq(self, 8);
                        self.emit_bcond_label(0, label);
                        cmp_eq(self, 6);
                        self.emit_bcond_label(0, label);
                    }
                    (BinOp::Le, false) => {
                        let skip = self.new_label();
                        cmp_eq(self, 8);
                        self.emit_bcond_label(0, skip);
                        cmp_eq(self, 6);
                        self.emit_bcond_label(0, skip);
                        self.emit_branch(label);
                        self.place_label(skip);
                    }
                    (BinOp::Ge, true) => {
                        cmp_eq(self, 2);
                        self.emit_bcond_label(0, label);
                        cmp_eq(self, 6);
                        self.emit_bcond_label(0, label);
                    }
                    (BinOp::Ge, false) => {
                        let skip = self.new_label();
                        cmp_eq(self, 2);
                        self.emit_bcond_label(0, skip);
                        cmp_eq(self, 6);
                        self.emit_bcond_label(0, skip);
                        self.emit_branch(label);
                        self.place_label(skip);
                    }
                    _ => return Err(BasicError::new("ARM compiler: bad FP comparison")),
                }
                Ok(())
            }
        }
    }

    fn fp_temp_alloc(&mut self) -> Result<u32> {
        if self.fp_temp_cursor >= 8 {
            return Err(BasicError::new("ARM compiler: float expression too deep"));
        }
        let reg = 8 + self.fp_temp_cursor as u32;
        self.fp_temp_cursor += 1;
        Ok(reg)
    }

    fn fp_temp_free(&mut self) {
        self.fp_temp_cursor = self.fp_temp_cursor.saturating_sub(1);
    }

    /// Two FP scratch regs (from d15 down) that are neither `dst`
    /// nor live pool temps.
    fn fp_scratches_except(&self, dst: u32) -> Result<(u32, u32)> {
        let live_start = 8u32;
        let live_end = 8 + self.fp_temp_cursor as u32;
        let mut found: Vec<u32> = Vec::new();
        for cand in [15u32, 14, 13, 12, 11, 10, 9, 8] {
            if cand != dst && !(live_start..live_end).contains(&cand) {
                found.push(cand);
                if found.len() == 2 {
                    break;
                }
            }
        }
        match (found.first(), found.get(1)) {
            (Some(a), Some(b)) => Ok((*a, *b)),
            _ => Err(BasicError::new("ARM compiler: float expression too deep")),
        }
    }

    // Arm32 single-precision transfer/convert helpers (s-regs).
    fn emit_vmov_s_gp(&mut self, sn: u32, rt: u32) {
        self.emit_word(
            0xEE00_0A10 | ((sn >> 1) << 16) | ((sn & 1) << 7) | (rt << 12),
            format!("vmov s{}, r{}", sn, rt),
        );
    }

    fn emit_vmov_gp_s(&mut self, rt: u32, sn: u32) {
        self.emit_word(
            0xEE10_0A10 | ((sn >> 1) << 16) | ((sn & 1) << 7) | (rt << 12),
            format!("vmov r{}, s{}", rt, sn),
        );
    }

    fn emit_vcvt_f64_u32(&mut self, d: u32, sn: u32) {
        self.emit_word(
            0xEEB8_0B40
                | ((d & 0xF) << 12)
                | ((d >> 4) << 22)
                | ((sn >> 1) & 0xF)
                | ((sn & 1) << 5),
            format!("vcvt.f64.u32 d{}, s{}", d, sn),
        );
    }

    fn emit_vcvt_f64_s32(&mut self, d: u32, sn: u32) {
        self.emit_word(
            0xEEB8_0BC0
                | ((d & 0xF) << 12)
                | ((d >> 4) << 22)
                | ((sn >> 1) & 0xF)
                | ((sn & 1) << 5),
            format!("vcvt.f64.s32 d{}, s{}", d, sn),
        );
    }

    fn emit_vcvt_s32_f64(&mut self, sn: u32, d: u32) {
        self.emit_word(
            0xEEBD_0BC0 | (d & 0xF) | ((d >> 4) << 5) | ((sn >> 1) << 12) | ((sn & 1) << 22),
            format!("vcvt.s32.f64 s{}, d{}", sn, d),
        );
    }

    fn emit_vcvt_u32_f64(&mut self, sn: u32, d: u32) {
        self.emit_word(
            0xEEBC_0BC0 | (d & 0xF) | ((d >> 4) << 5) | ((sn >> 1) << 12) | ((sn & 1) << 22),
            format!("vcvt.u32.f64 s{}, d{}", sn, d),
        );
    }

    /// Signed i64 in GP reg pair (lo,hi) -> FP dreg. Arm32 clobbers
    /// GP r10/r11 and FP scratch regs, negates the pair in place
    /// (lo/hi contents are destroyed for negative inputs); lo/hi
    /// must not be r10/r11.
    fn emit_conv_int_to_fp(&mut self, dreg: u32, lo: u32, hi: u32) -> Result<()> {
        // Arm32 sequence uses r10/r11, so shuffle pair inputs out
        // of those registers first if needed.
        let (mut lo, mut hi) = (lo, hi);
        if self.mode == ArmMode::Arm32 && (lo == 10 || lo == 11 || hi == 10 || hi == 11) {
            if lo == 3 || lo == 10 || lo == 11 {
                self.emit_move(2, lo)?;
                lo = 2;
            }
            if hi == 10 || hi == 11 {
                self.emit_move(3, hi)?;
                hi = 3;
            }
        }
        debug_assert!(
            self.mode == ArmMode::Arm64 || (lo != 10 && lo != 11 && hi != 10 && hi != 11)
        );
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(
                    0x9E62_0000 | (lo << 5) | dreg,
                    format!("scvtf d{}, x{}", dreg, lo),
                );
                Ok(())
            }
            ArmMode::Arm32 => {
                let (tmp, _other) = self.fp_scratches_except(dreg)?;
                let stmp = tmp * 2;
                let neg_label = self.new_label();
                let is_pos = self.new_label();
                let done = self.new_label();
                // Sign check on hi word; negate pair if negative.
                self.emit_cmp_imm(hi, 0);
                self.emit_bcond_label(0xB, neg_label); // lt
                self.emit_imm(11, 0)?;
                self.emit_branch(is_pos);
                self.place_label(neg_label);
                self.emit_imm(11, 1)?;
                self.emit_imm(10, 0)?;
                self.emit_word(
                    0xE050_0000 | (10 << 16) | (lo << 12) | lo,
                    format!("subs r{}, r10, r{}", lo, lo),
                );
                self.emit_word(
                    0xE0C0_0000 | (10 << 16) | (hi << 12) | hi,
                    format!("sbc r{}, r10, r{}", hi, hi),
                );
                self.place_label(is_pos);
                // dreg = u32(hi) as f64
                self.emit_vmov_s_gp(stmp, hi);
                self.emit_vcvt_f64_u32(dreg, stmp);
                // dreg *= 2^32; dreg += u32(lo)
                self.emit_fp_load_const(tmp, 4294967296.0)?;
                self.emit_fp_binop(BinOp::Mul, dreg, dreg, tmp)?;
                self.emit_vmov_s_gp(stmp, lo);
                self.emit_vcvt_f64_u32(tmp, stmp);
                self.emit_fp_binop(BinOp::Add, dreg, dreg, tmp)?;
                self.emit_cmp_imm(11, 0);
                self.emit_bcond_label(0, done);
                self.emit_fp_unary(0, dreg, dreg)?;
                self.place_label(done);
                Ok(())
            }
        }
    }

    /// FP dreg -> signed i64 in GP pair (lo,hi), truncating toward
    /// zero and saturating (matching Rust `as` conversion).
    fn emit_conv_fp_to_int(&mut self, lo: u32, hi: u32, dreg: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(
                    0x9E78_0000 | (dreg << 5) | lo,
                    format!("fcvtzs x{}, d{}", lo, dreg),
                );
                self.emit_word(
                    0x937F_FC00 | (lo << 5) | hi,
                    format!("asr x{}, x{}, #63", hi, lo),
                );
                Ok(())
            }
            ArmMode::Arm32 => {
                let (a, b) = self.fp_scratches_except(dreg)?;
                let stmp = b * 2;
                let saturate = self.new_label();
                let lo_pos = self.new_label();
                let done = self.new_label();
                // |x| >= 2^63 saturates.
                self.emit_fp_unary(1, a, dreg)?;
                self.emit_fp_load_const(b, 9223372036854775808.0)?;
                self.emit_fp_cmp(a, b);
                self.emit_fp_bcond(BinOp::Ge, saturate, true)?; // ge
                                                                // hi = trunc(x * 2^-32) as s32
                self.emit_fp_load_const(b, 1.0 / 4294967296.0)?;
                self.emit_fp_binop(BinOp::Mul, a, dreg, b)?;
                self.emit_vcvt_s32_f64(stmp, a);
                self.emit_vmov_gp_s(hi, stmp);
                // rem = x - hi*2^32
                self.emit_vmov_s_gp(stmp, hi);
                self.emit_vcvt_f64_s32(a, stmp);
                self.emit_fp_load_const(b, 4294967296.0)?;
                self.emit_fp_binop(BinOp::Mul, a, a, b)?;
                self.emit_fp_binop(BinOp::Sub, a, dreg, a)?;
                // lo = trunc(rem): u32 path for rem >= 0, s32 otherwise
                self.emit_fp_load_const(b, 0.0)?;
                self.emit_fp_cmp(a, b);
                self.emit_fp_bcond(BinOp::Ge, lo_pos, true)?; // ge
                self.emit_vcvt_s32_f64(stmp, a);
                self.emit_vmov_gp_s(lo, stmp);
                // lo_signed < 0: i64 = hi*2^32 + lo_signed needs hi-1
                // (but trunc(rem)==0 for -1<rem<0 needs no adjustment).
                self.emit_cmp_imm(lo, 0);
                self.emit_bcond_label(0, done); // eq => no adjust
                self.emit_sub_imm(hi, hi, 1)?;
                self.emit_branch(done);
                self.place_label(lo_pos);
                self.emit_vcvt_u32_f64(stmp, a);
                self.emit_vmov_gp_s(lo, stmp);
                self.emit_branch(done);
                self.place_label(saturate);
                self.emit_fp_load_const(b, 0.0)?;
                self.emit_fp_cmp(dreg, b);
                let pos_sat = self.new_label();
                self.emit_fp_bcond(BinOp::Ge, pos_sat, true)?; // ge => positive
                self.emit_imm(hi, -2147483648)?;
                self.emit_imm(lo, 0)?;
                self.emit_branch(done);
                self.place_label(pos_sat);
                self.emit_imm(hi, 2147483647)?;
                self.emit_imm(lo, 0)?;
                self.place_label(done);
                Ok(())
            }
        }
    }

    /// dreg = floor(dreg).
    fn emit_fp_floor(&mut self, dreg: u32) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_word(
                    0x1E65_4000 | (dreg << 5) | dreg,
                    format!("frintm d{}, d{}", dreg, dreg),
                );
                Ok(())
            }
            ArmMode::Arm32 => {
                let (a, b) = self.fp_scratches_except(dreg)?;
                let done = self.new_label();
                self.emit_fp_load_const(b, 0.0)?;
                self.emit_fp_binop(BinOp::Add, a, dreg, b)?;
                self.emit_conv_fp_to_int(9, 10, a)?;
                self.emit_conv_int_to_fp(a, 9, 10)?;
                self.emit_fp_cmp(a, dreg);
                self.emit_fp_bcond(BinOp::Le, done, true)?; // le => already floored
                self.emit_fp_load_const(b, 1.0)?;
                self.emit_fp_binop(BinOp::Sub, a, a, b)?;
                self.place_label(done);
                self.emit_fp_load_const(b, 0.0)?;
                self.emit_fp_binop(BinOp::Add, dreg, a, b)?;
                Ok(())
            }
        }
    }

    // GP helpers for the transcendental routines below. All
    // templates verified against the assembler for both targets.
    fn emit_gp_and_imm_mask(&mut self, rd: u32, rn: u32, mask: u32) {
        match self.mode {
            ArmMode::Arm64 => {
                // AND (immediate), mask of the form 2^k-1 with N=1.
                let imms = mask.trailing_ones().saturating_sub(1);
                self.emit_word(
                    0x9240_0000 | (imms << 10) | (rn << 5) | rd,
                    format!("and x{}, x{}, #{}", rd, rn, mask),
                );
            }
            ArmMode::Arm32 => self.emit_word(
                0xE200_0000 | (rn << 16) | (rd << 12) | mask,
                format!("and r{}, r{}, #{}", rd, rn, mask),
            ),
        }
    }

    fn emit_gp_and_reg(&mut self, rd: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x8A00_0000 | (rm << 16) | (rn << 5) | rd,
                format!("and x{}, x{}, x{}", rd, rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE000_0000 | (rn << 16) | (rd << 12) | rm,
                format!("and r{}, r{}, r{}", rd, rn, rm),
            ),
        }
    }

    fn emit_gp_orr_reg(&mut self, rd: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xAA00_0000 | (rm << 16) | (rn << 5) | rd,
                format!("orr x{}, x{}, x{}", rd, rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE180_0000 | (rn << 16) | (rd << 12) | rm,
                format!("orr r{}, r{}, r{}", rd, rn, rm),
            ),
        }
    }

    fn emit_lsl_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xD340_0000
                    | (1 << 22)
                    | ((64 - shift) << 16)
                    | ((63 - shift) << 10)
                    | (rn << 5)
                    | rd,
                format!("lsl x{}, x{}, #{}", rd, rn, shift),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE1A0_0000 | (shift << 7) | (rd << 12) | rn,
                format!("lsl r{}, r{}, #{}", rd, rn, shift),
            ),
        }
    }

    fn emit_lsr_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xD340_0000 | (1 << 22) | (shift << 16) | (63 << 10) | (rn << 5) | rd,
                format!("lsr x{}, x{}, #{}", rd, rn, shift),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE1A0_0000 | (shift << 7) | (1 << 5) | (rd << 12) | rn,
                format!("lsr r{}, r{}, #{}", rd, rn, shift),
            ),
        }
    }

    /// One FP scratch register (d15 down) that is neither excluded
    /// nor a live pool temp.
    fn fp_scratch_for(&self, exclude: &[u32]) -> Result<u32> {
        let live_start = 8u32;
        let live_end = 8 + self.fp_temp_cursor as u32;
        for cand in [15u32, 14, 13, 12, 11, 10, 9, 8] {
            if !exclude.contains(&cand) && !(live_start..live_end).contains(&cand) {
                return Ok(cand);
            }
        }
        Err(BasicError::new("ARM compiler: float expression too deep"))
    }

    /// dst = src (FP register copy via multiply by 1.0).
    fn emit_fp_copy(&mut self, dst: u32, src: u32) -> Result<()> {
        if dst == src {
            return Ok(());
        }
        let sc = self.fp_scratch_for(&[dst, src])?;
        self.emit_fp_load_const(sc, 1.0)?;
        self.emit_fp_binop(BinOp::Mul, dst, src, sc)
    }

    /// Raises `msg` if |dst| >= inf (NaN passes through: its
    /// comparisons are unordered and do not take the branch).
    fn emit_fp_raise_if_inf(&mut self, dst: u32, msg: &str, code: i64) -> Result<()> {
        let (a, b) = self.fp_scratches_except(dst)?;
        self.emit_fp_load_const(b, f64::INFINITY)?;
        self.emit_fp_unary(1, a, dst)?;
        self.emit_fp_cmp(a, b);
        let bad = self.new_label();
        let done = self.new_label();
        self.emit_fp_bcond(BinOp::Ge, bad, true)?;
        self.emit_branch(done);
        self.place_label(bad);
        self.emit_raise_error(msg, code)?;
        self.place_label(done);
        Ok(())
    }

    /// acc = acc - rn*rm with a single rounding (FMADD/FMSUB
    /// family; Arm32 VFMS keeps the accumulator in the dest).
    /// Used for accurate range reduction. Encodings verified
    /// against the assembler for both targets.
    fn emit_fp_fmsub(&mut self, acc: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x1F40_8000 | (rm << 16) | (acc << 10) | (rn << 5) | acc,
                format!("fmsub d{}, d{}, d{}, d{}", acc, rn, rm, acc),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xEEA0_0B40
                    | ((rn & 0xF) << 16)
                    | ((rn >> 4) << 7)
                    | ((acc & 0xF) << 12)
                    | ((acc >> 4) << 22)
                    | (rm & 0xF)
                    | ((rm >> 4) << 5),
                format!("vfms.f64 d{}, d{}, d{}", acc, rn, rm),
            ),
        }
    }

    /// dst = Horner(coeffs, r2) [* r], where coeffs are powers of
    /// r2 ascending (coeffs[0] is the constant term).
    fn emit_horner(
        &mut self,
        dst: u32,
        r: u32,
        r2: u32,
        coeffs: &[f64],
        multiply_by_r: bool,
    ) -> Result<()> {
        let mut iter = coeffs.iter().rev();
        let first = iter.next().copied().unwrap_or(1.0);
        self.emit_fp_load_const(dst, first)?;
        for coeff in iter {
            self.emit_fp_binop(BinOp::Mul, dst, dst, r2)?;
            let sc = self.fp_scratch_for(&[dst, r, r2])?;
            self.emit_fp_load_const(sc, *coeff)?;
            self.emit_fp_binop(BinOp::Add, dst, dst, sc)?;
        }
        if multiply_by_r {
            self.emit_fp_binop(BinOp::Mul, dst, dst, r)?;
        }
        Ok(())
    }

    /// dst = sin(dst) (cos=false) or cos(dst), in place. Mirrors
    /// the runtime approx_sin_cos: reduce modulo pi/2 with a
    /// three-way split constant, evaluate Taylor polynomials on
    /// the remainder (|r| <= pi/4), select by quadrant. GP r4
    /// holds the sign flag, r5/r6 the quadrant count.
    fn emit_fp_sin_cos(&mut self, dst: u32, cos: bool) -> Result<()> {
        let kf = self.fp_temp_alloc()?;
        let s = self.fp_temp_alloc()?;
        let c = self.fp_temp_alloc()?;
        let r2 = self.fp_temp_alloc()?;
        let result = (|| {
            // Sign flag (sin is odd; cos ignores it).
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(dst, sc);
            let isneg = self.new_label();
            let notneg = self.new_label();
            self.emit_fp_bcond(BinOp::Lt, isneg, true)?;
            self.emit_imm(4, 0)?;
            self.emit_branch(notneg);
            self.place_label(isneg);
            self.emit_imm(4, 1)?;
            self.place_label(notneg);
            self.emit_fp_unary(1, dst, dst)?; // fabs
                                              // kf = floor(|x| * 2/pi + 0.5)
            let sc = self.fp_scratch_for(&[dst, kf])?;
            self.emit_fp_load_const(sc, core::f64::consts::FRAC_2_PI)?;
            self.emit_fp_binop(BinOp::Mul, kf, dst, sc)?;
            let sc = self.fp_scratch_for(&[dst, kf])?;
            self.emit_fp_load_const(sc, 0.5)?;
            self.emit_fp_binop(BinOp::Add, kf, kf, sc)?;
            self.emit_fp_floor(kf)?;
            self.emit_conv_fp_to_int(5, 6, kf)?;
            // r = |x| - kf*p1 - kf*p2 - kf*p3 in dst, where
            // p1+p2+p3 is the *real* pi/2 in three 33-bit chunks
            // (splitting the f64 pi/2 would make the remainder
            // identically zero at multiples of pi/2, losing e.g.
            // sin(pi) = 1.22e-16).
            let p1 = 1.5707963267341256f64;
            let p2 = 6.077100506303966e-11f64;
            let p3 = 2.0222662487959506e-21f64;
            for p in [p1, p2, p3] {
                let sc = self.fp_scratch_for(&[dst, kf, s])?;
                self.emit_fp_load_const(sc, p)?;
                // FMA keeps the remainder accurate near zero
                // crossings (e.g. sin(pi) ~ 1.22e-16, not 0).
                self.emit_fp_fmsub(dst, kf, sc);
            }
            self.emit_fp_binop(BinOp::Mul, r2, dst, dst)?;
            let sin_coeffs = [
                1.0,
                -1.0 / 6.0,
                1.0 / 120.0,
                -1.0 / 5040.0,
                1.0 / 362880.0,
                -1.0 / 39916800.0,
                1.0 / 6227020800.0,
                -1.0 / 1307674368000.0,
                1.0 / 355687428096000.0,
            ];
            let cos_coeffs = [
                1.0,
                -1.0 / 2.0,
                1.0 / 24.0,
                -1.0 / 720.0,
                1.0 / 40320.0,
                -1.0 / 3628800.0,
                1.0 / 479001600.0,
                -1.0 / 87178291200.0,
                1.0 / 20922789888000.0,
            ];
            self.emit_horner(s, dst, r2, &sin_coeffs, true)?;
            self.emit_horner(c, dst, r2, &cos_coeffs, false)?;
            // Quadrant = k mod 4 in r6.
            self.emit_gp_and_imm_mask(6, 5, 3);
            let q0 = self.new_label();
            let q1 = self.new_label();
            let q2 = self.new_label();
            let done = self.new_label();
            let sel_done = self.new_label();
            self.emit_cmp_imm(6, 0);
            self.emit_bcond_label(0, q0);
            self.emit_cmp_imm(6, 1);
            self.emit_bcond_label(0, q1);
            self.emit_cmp_imm(6, 2);
            self.emit_bcond_label(0, q2);
            // q3 fallthrough: sin -> -c, cos -> s
            if cos {
                self.emit_fp_copy(dst, s)?;
            } else {
                self.emit_fp_unary(0, dst, c)?;
            }
            self.emit_branch(sel_done);
            self.place_label(q0);
            if cos {
                self.emit_fp_copy(dst, c)?;
            } else {
                self.emit_fp_copy(dst, s)?;
            }
            self.emit_branch(sel_done);
            self.place_label(q1);
            if cos {
                self.emit_fp_unary(0, dst, s)?;
            } else {
                self.emit_fp_copy(dst, c)?;
            }
            self.emit_branch(sel_done);
            self.place_label(q2);
            if cos {
                self.emit_fp_unary(0, dst, c)?;
            } else {
                self.emit_fp_unary(0, dst, s)?;
            }
            self.place_label(sel_done);
            if !cos {
                self.emit_cmp_imm(4, 0);
                self.emit_bcond_label(0, done);
                self.emit_fp_unary(0, dst, dst)?;
            }
            self.place_label(done);
            Ok(())
        })();
        self.fp_temp_free();
        self.fp_temp_free();
        self.fp_temp_free();
        self.fp_temp_free();
        result
    }

    /// dst = atan(dst), in place. Sign symmetry, complement for
    /// v > 1, two half-angle reductions (result x4), then the
    /// Taylor series. Mirrors runtime approx_atan (10 terms).
    fn emit_fp_atan(&mut self, dst: u32) -> Result<()> {
        let a = self.fp_temp_alloc()?;
        let t = self.fp_temp_alloc()?;
        let result = (|| {
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(dst, sc);
            let isneg = self.new_label();
            let notneg = self.new_label();
            self.emit_fp_bcond(BinOp::Lt, isneg, true)?;
            self.emit_imm(4, 0)?; // sign flag
            self.emit_branch(notneg);
            self.place_label(isneg);
            self.emit_imm(4, 1)?;
            self.place_label(notneg);
            self.emit_fp_unary(1, dst, dst)?; // fabs
            self.emit_imm(6, 0)?; // complement flag
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_cmp(dst, sc);
            let comp = self.new_label();
            let nocomp = self.new_label();
            self.emit_fp_bcond(BinOp::Gt, comp, true)?;
            self.emit_branch(nocomp);
            self.place_label(comp);
            self.emit_imm(6, 1)?;
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_binop(BinOp::Div, dst, sc, dst)?;
            self.place_label(nocomp);
            // Two half-angle reductions.
            for _ in 0..2 {
                self.emit_fp_binop(BinOp::Mul, a, dst, dst)?;
                let one = self.fp_scratch_for(&[dst, a])?;
                self.emit_fp_load_const(one, 1.0)?;
                self.emit_fp_binop(BinOp::Add, a, a, one)?;
                self.emit_fp_unary(2, a, a)?; // sqrt
                let one = self.fp_scratch_for(&[dst, a])?;
                self.emit_fp_load_const(one, 1.0)?;
                self.emit_fp_binop(BinOp::Add, a, a, one)?;
                self.emit_fp_binop(BinOp::Div, dst, dst, a)?;
            }
            // Taylor series; a becomes v^2, t is the running term.
            self.emit_fp_binop(BinOp::Mul, a, dst, dst)?;
            self.emit_fp_copy(t, dst)?;
            for i in 1..=10u32 {
                self.emit_fp_binop(BinOp::Mul, t, t, a)?;
                let sc = self.fp_scratch_for(&[dst, a, t])?;
                self.emit_fp_load_const(sc, (2 * i + 1) as f64)?;
                self.emit_fp_binop(BinOp::Div, sc, t, sc)?;
                if i % 2 == 1 {
                    self.emit_fp_binop(BinOp::Sub, dst, dst, sc)?;
                } else {
                    self.emit_fp_binop(BinOp::Add, dst, dst, sc)?;
                }
            }
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 4.0)?;
            self.emit_fp_binop(BinOp::Mul, dst, dst, sc)?;
            self.emit_cmp_imm(6, 0);
            let nocomp2 = self.new_label();
            self.emit_bcond_label(0, nocomp2);
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, core::f64::consts::FRAC_PI_2)?;
            self.emit_fp_binop(BinOp::Sub, dst, sc, dst)?;
            self.place_label(nocomp2);
            self.emit_cmp_imm(4, 0);
            let done = self.new_label();
            self.emit_bcond_label(0, done);
            self.emit_fp_unary(0, dst, dst)?;
            self.place_label(done);
            Ok(())
        })();
        self.fp_temp_free();
        self.fp_temp_free();
        result
    }

    /// dst = exp(dst), in place. Overflow yields +inf (callers
    /// raise "Exp range"/"Number too big" as appropriate);
    /// deep underflow yields 0. Mirrors runtime approx_exp:
    /// k = round(x*log2e), r = x - k*ln2 (split), Taylor series,
    /// scale by 2^k constructed in GP registers.
    fn emit_fp_exp(&mut self, dst: u32) -> Result<()> {
        let kf = self.fp_temp_alloc()?;
        let ser = self.fp_temp_alloc()?;
        let result = (|| {
            let done = self.new_label();
            let over = self.new_label();
            let under = self.new_label();
            // x > ln(max finite) => inf
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 709.782712893384)?;
            self.emit_fp_cmp(dst, sc);
            self.emit_fp_bcond(BinOp::Gt, over, true)?;
            // kf = floor(x*log2e + 0.5)
            let sc = self.fp_scratch_for(&[dst, kf])?;
            self.emit_fp_load_const(sc, core::f64::consts::LOG2_E)?;
            self.emit_fp_binop(BinOp::Mul, kf, dst, sc)?;
            let sc = self.fp_scratch_for(&[dst, kf])?;
            self.emit_fp_load_const(sc, 0.5)?;
            self.emit_fp_binop(BinOp::Add, kf, kf, sc)?;
            self.emit_fp_floor(kf)?;
            // r = x - kf*ln2_hi - kf*ln2_lo in dst
            let ln2 = core::f64::consts::LN_2;
            let ln2_hi = f64::from_bits(ln2.to_bits() & !0xFFFF_FFFFu64);
            let ln2_lo = ln2 - ln2_hi;
            for part in [ln2_hi, ln2_lo] {
                let sc = self.fp_scratch_for(&[dst, kf, ser])?;
                self.emit_fp_load_const(sc, part)?;
                self.emit_fp_fmsub(dst, kf, sc);
            }
            // ser = exp(r) by Taylor (Horner in r, coeffs 1/i!).
            self.emit_fp_load_const(ser, 1.0 / 20922789888000.0)?; // 1/16!
            for i in (0..=15u32).rev() {
                self.emit_fp_binop(BinOp::Mul, ser, ser, dst)?;
                let fact: f64 = (1..=i).map(|k| k as f64).product();
                let sc = self.fp_scratch_for(&[dst, kf, ser])?;
                self.emit_fp_load_const(sc, 1.0 / fact)?;
                self.emit_fp_binop(BinOp::Add, ser, ser, sc)?;
            }
            // ki in GP r5 (lo) / r6 (hi)
            self.emit_conv_fp_to_int(5, 6, kf)?;
            self.emit_imm(7, 1024)?;
            self.emit_cmp_reg(5, 7);
            self.emit_bcond_label(0xA, over); // ge => overflow
            self.emit_imm(7, -1023)?;
            self.emit_cmp_reg(5, 7);
            self.emit_bcond_label(0xB, under); // lt => underflow
                                               // Scale bits: (ki+1023) << 52 in the GP pair, then fmov.
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_add_imm(5, 5, 1023)?;
                    self.emit_lsl_imm(5, 5, 52);
                    self.emit_fmov_gp_fp(kf, 5, 6)?;
                }
                ArmMode::Arm32 => {
                    self.emit_imm(7, 1023)?;
                    self.emit_add_regs(6, 5, 7);
                    self.emit_lsl_imm(6, 6, 20);
                    self.emit_imm(7, 0)?;
                    self.emit_fmov_gp_fp(kf, 7, 6)?;
                }
            }
            self.emit_fp_binop(BinOp::Mul, dst, ser, kf)?;
            self.emit_branch(done);
            self.place_label(over);
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, f64::INFINITY)?;
            self.emit_fp_copy(dst, sc)?;
            self.emit_branch(done);
            self.place_label(under);
            self.emit_fp_load_const(dst, 0.0)?;
            self.place_label(done);
            Ok(())
        })();
        self.fp_temp_free();
        self.fp_temp_free();
        result
    }

    /// dst = ln(dst), in place. Caller must have checked dst > 0.
    /// Splits exponent/mantissa from the bit pattern in GP regs;
    /// ln(m) via 2*atanh((m-1)/(m+1)) series (12 terms).
    fn emit_fp_ln(&mut self, dst: u32) -> Result<()> {
        let tm = self.fp_temp_alloc()?;
        let tt = self.fp_temp_alloc()?;
        let result = (|| {
            // Bits into GP pair r5 (lo) / r6 (hi); exponent e in r6.
            self.emit_fmov_fp_gp(5, 6, dst)?;
            match self.mode {
                ArmMode::Arm64 => {
                    self.emit_move(6, 5)?;
                    self.emit_lsr_imm(6, 6, 52);
                    self.emit_gp_and_imm_mask(6, 6, 0x7FF);
                    self.emit_sub_imm(6, 6, 1023)?;
                    self.emit_imm(7, 0x000F_FFFF_FFFF_FFFF)?;
                    self.emit_gp_and_reg(5, 5, 7);
                    self.emit_imm(7, 0x3FF0_0000_0000_0000u64 as i64)?;
                    self.emit_gp_orr_reg(5, 5, 7);
                }
                ArmMode::Arm32 => {
                    // Preserve the hi word in r4 for exponent
                    // extraction; build the mantissa hi word in r6
                    // first (Arm64 keeps them in x6/x5 separately).
                    self.emit_move(4, 6)?;
                    self.emit_imm(7, 0x000F_FFFF)?;
                    self.emit_gp_and_reg(6, 6, 7);
                    self.emit_imm(7, 0x3FF0_0000)?;
                    self.emit_gp_orr_reg(6, 6, 7);
                    // Exponent field sits at hi-word bits 30..20.
                    self.emit_lsr_imm(4, 4, 20);
                    self.emit_imm(7, 0x7FF)?;
                    self.emit_gp_and_reg(4, 4, 7);
                    self.emit_imm(7, 1023)?;
                    self.emit_sub_regs(4, 4, 7);
                }
            }
            self.emit_fmov_gp_fp(tm, 5, 6)?; // mantissa in [1, 2)
                                             // tt = (m-1)/(m+1)
            let sc = self.fp_scratch_for(&[dst, tm, tt])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_binop(BinOp::Sub, tt, tm, sc)?;
            let sc = self.fp_scratch_for(&[dst, tm, tt])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_binop(BinOp::Add, tm, tm, sc)?;
            self.emit_fp_binop(BinOp::Div, tt, tt, tm)?;
            // Series in dst; tm becomes the running term.
            self.emit_fp_copy(dst, tt)?;
            self.emit_fp_copy(tm, tt)?;
            for i in 1..=12u32 {
                let t2 = self.fp_scratch_for(&[dst, tm, tt])?;
                self.emit_fp_binop(BinOp::Mul, t2, tt, tt)?;
                self.emit_fp_binop(BinOp::Mul, tm, tm, t2)?;
                let sc = self.fp_scratch_for(&[dst, tm, tt, t2])?;
                self.emit_fp_load_const(sc, (2 * i + 1) as f64)?;
                self.emit_fp_binop(BinOp::Div, sc, tm, sc)?;
                self.emit_fp_binop(BinOp::Add, dst, dst, sc)?;
            }
            let sc = self.fp_scratch_for(&[dst])?;
            self.emit_fp_load_const(sc, 2.0)?;
            self.emit_fp_binop(BinOp::Mul, dst, dst, sc)?;
            // + e*ln2 (e in GP r6 on Arm64, r4 on Arm32;
            // sign-extend the pair on Arm32)
            let (e_reg, e_hi) = match self.mode {
                ArmMode::Arm64 => (6, 7),
                ArmMode::Arm32 => (4, 7),
            };
            if self.mode == ArmMode::Arm32 {
                self.emit_move(7, 4)?;
                self.emit_word(
                    0xE1A0_0000 | (31 << 7) | (2 << 5) | (7 << 12) | 7,
                    "asr r7, r7, #31",
                );
            }
            self.emit_conv_int_to_fp(tt, e_reg, e_hi)?;
            let sc = self.fp_scratch_for(&[dst, tt])?;
            self.emit_fp_load_const(sc, core::f64::consts::LN_2)?;
            self.emit_fp_binop(BinOp::Mul, tt, tt, sc)?;
            self.emit_fp_binop(BinOp::Add, dst, dst, tt)?;
            Ok(())
        })();
        self.fp_temp_free();
        self.fp_temp_free();
        result
    }

    /// dst = asin(dst) via atan(x/sqrt(1-x*x)); caller checks the
    /// domain |x| <= 1 (endpoints give atan(inf) = pi/2).
    fn emit_fp_asin(&mut self, dst: u32) -> Result<()> {
        let t = self.fp_temp_alloc()?;
        let result = (|| {
            self.emit_fp_binop(BinOp::Mul, t, dst, dst)?;
            let sc = self.fp_scratch_for(&[dst, t])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_binop(BinOp::Sub, t, sc, t)?;
            self.emit_fp_unary(2, t, t)?; // sqrt
            self.emit_fp_binop(BinOp::Div, dst, dst, t)?;
            self.emit_fp_atan(dst)
        })();
        self.fp_temp_free();
        result
    }

    /// dst = dst ** expo_reg, in place (hosted POW semantics:
    /// 0^negative is "Division by zero", negative base with a
    /// non-integral exponent is "Log range", NaN is "Log range",
    /// overflow is "Number too big"). Integral exponents use
    /// exponentiation by squaring (exact for small cases);
    /// otherwise exp(expo * ln(base)) for base > 0.
    fn emit_fp_pow(&mut self, dst: u32, expo: u32) -> Result<()> {
        let te = self.fp_temp_alloc()?;
        let res = self.fp_temp_alloc()?;
        let factor = self.fp_temp_alloc()?;
        (|| {
            let done = self.new_label();
            let finite_check = self.new_label();
            let gen_path = self.new_label();
            let check = self.new_label();
            // base == 0 && expo < 0 => Division by zero
            let sc = self.fp_scratch_for(&[dst, expo])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(dst, sc);
            self.emit_fp_bcond(BinOp::Ne, check, true)?;
            let sc = self.fp_scratch_for(&[dst, expo])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(expo, sc);
            self.emit_fp_bcond(BinOp::Ge, check, true)?;
            self.emit_raise_error("Division by zero", 18)?;
            self.place_label(check);
            // Integral exponent? te = floor(expo); expo == te?
            self.emit_fp_copy(te, expo)?;
            self.emit_fp_floor(te)?;
            self.emit_fp_cmp(expo, te);
            self.emit_fp_bcond(BinOp::Ne, gen_path, true)?;
            // ---- integer-exponent path (by squaring) ----
            // Sign flag in GP r4; magnitude exponent in te.
            let sc = self.fp_scratch_for(&[dst, expo, te])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(expo, sc);
            let negflag = self.new_label();
            let negdone = self.new_label();
            self.emit_fp_bcond(BinOp::Lt, negflag, true)?;
            self.emit_imm(4, 0)?;
            self.emit_branch(negdone);
            self.place_label(negflag);
            self.emit_imm(4, 1)?;
            self.place_label(negdone);
            self.emit_fp_unary(1, te, te)?; // fabs(expo)
            self.emit_conv_fp_to_int(5, 6, te)?; // ki magnitude
            self.emit_fp_load_const(res, 1.0)?;
            self.emit_fp_copy(factor, dst)?;
            let loop_top = self.new_label();
            let loop_body = self.new_label();
            let loop_done = self.new_label();
            let skip_mul = self.new_label();
            self.place_label(loop_top);
            self.emit_cmp_imm(5, 0);
            self.emit_bcond_label(1, loop_body); // ne
            if self.mode == ArmMode::Arm32 {
                self.emit_cmp_imm(6, 0);
                self.emit_bcond_label(1, loop_body); // ne (hi word)
            }
            self.emit_branch(loop_done);
            self.place_label(loop_body);
            self.emit_gp_and_imm_mask(7, 5, 1);
            self.emit_cmp_imm(7, 0);
            self.emit_bcond_label(0, skip_mul); // eq => bit clear
            self.emit_fp_binop(BinOp::Mul, res, res, factor)?;
            self.place_label(skip_mul);
            self.emit_fp_binop(BinOp::Mul, factor, factor, factor)?;
            match self.mode {
                ArmMode::Arm64 => self.emit_lsr_imm(5, 5, 1),
                ArmMode::Arm32 => {
                    self.emit_gp_and_imm_mask(7, 5, 1);
                    self.emit_lsl_imm(7, 7, 31);
                    self.emit_lsr_imm(6, 6, 1);
                    self.emit_gp_orr_reg(6, 6, 7);
                    self.emit_lsr_imm(5, 5, 1);
                }
            }
            self.emit_branch(loop_top);
            self.place_label(loop_done);
            self.emit_cmp_imm(4, 0);
            let posres = self.new_label();
            self.emit_bcond_label(0, posres); // eq => positive expo
            let sc = self.fp_scratch_for(&[dst, res])?;
            self.emit_fp_load_const(sc, 1.0)?;
            self.emit_fp_binop(BinOp::Div, dst, sc, res)?;
            self.emit_branch(finite_check);
            self.place_label(posres);
            self.emit_fp_copy(dst, res)?;
            self.emit_branch(finite_check);
            // ---- general path ----
            self.place_label(gen_path);
            let sc = self.fp_scratch_for(&[dst, expo])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(dst, sc);
            let base_nonneg = self.new_label();
            self.emit_fp_bcond(BinOp::Ge, base_nonneg, true)?;
            self.emit_raise_error("Log range", 22)?;
            self.place_label(base_nonneg);
            // base == 0 (expo > 0 here) => 0
            let sc = self.fp_scratch_for(&[dst, expo])?;
            self.emit_fp_load_const(sc, 0.0)?;
            self.emit_fp_cmp(dst, sc);
            let gen_compute = self.new_label();
            self.emit_fp_bcond(BinOp::Ne, gen_compute, true)?;
            self.emit_fp_load_const(dst, 0.0)?;
            self.emit_branch(finite_check);
            self.place_label(gen_compute);
            // Int-path temps are dead here; free them (compile-time
            // cursor only) so ln/exp below have pool room.
            self.fp_temp_free();
            self.fp_temp_free();
            self.fp_temp_free();
            let tb = self.fp_temp_alloc()?;
            self.emit_fp_copy(tb, dst)?;
            self.emit_fp_ln(tb)?;
            self.emit_fp_binop(BinOp::Mul, tb, tb, expo)?;
            self.emit_fp_exp(tb)?;
            self.emit_fp_copy(dst, tb)?;
            self.fp_temp_free();
            // ---- finite check ----
            self.place_label(finite_check);
            self.emit_fp_cmp(dst, dst);
            let nan_bad = self.new_label();
            let inf_check = self.new_label();
            self.emit_fp_bcond(BinOp::Ne, nan_bad, true)?; // unordered
            self.emit_branch(inf_check);
            self.place_label(nan_bad);
            self.emit_raise_error("Log range", 22)?;
            self.place_label(inf_check);
            self.emit_fp_raise_if_inf(dst, "Number too big", 20)?;
            self.place_label(done);
            Ok(())
        })()
    }

    /// Raises a runtime BASIC error: sets ERR/ERL/REPORT$ then
    /// branches to the handler (or program end), as emit_error_stmt.
    fn emit_raise_error(&mut self, message: &str, code: i64) -> Result<()> {
        let err_off = self.error_cell(0);
        let erl_off = self.error_cell(1);
        let report_off = self.error_cell(2);
        self.emit_imm(0, code)?;
        self.emit_store_private_num(0, err_off)?;
        self.emit_imm(0, self.current_line as i64)?;
        self.emit_store_private_num(0, erl_off)?;
        let offset = self.data.len();
        self.data.extend_from_slice(message.as_bytes());
        self.emit_adr(1, offset);
        self.emit_imm(2, message.len() as i64)?;
        self.emit_store_private_pair(1, 2, report_off)?;
        self.emit_error_tail()
    }

    fn emit_error_tail(&mut self) -> Result<()> {
        let active_off = self.error_cell(4);
        if let Some(label) = self.return_label {
            return self.emit_branch_default_return(label);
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

    /// Whether this expression's value is a float in the native
    /// model: plain (non-%) variables and literals are float,
    /// % variables are integers, strings are separate.
    fn is_float_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Number(_) => true,
            Expr::Var(name) => {
                let upper = name.to_ascii_uppercase();
                !matches!(upper.as_str(), "TRUE" | "FALSE" | "ERR" | "ERL" | "TIME")
                    && !name.ends_with('%')
                    && !name.ends_with('$')
                    && !name.contains('.')
            }
            Expr::Unary(UnOp::Neg, inner) => self.is_float_expr(inner),
            Expr::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, left, right) => {
                self.is_float_expr(left) || self.is_float_expr(right)
            }
            Expr::Binary(BinOp::Pow, left, right) => {
                self.is_float_pow_operand(left)
                    || self.is_float_pow_operand(right)
                    || Self::is_negative_exponent(right)
                    || Self::is_large_literal_exponent(right)
            }
            Expr::Call(name, _) => {
                let upper = name.to_ascii_uppercase();
                if upper == "PI" {
                    return true;
                }
                if matches!(
                    upper.as_str(),
                    "ABS"
                        | "SGN"
                        | "INT"
                        | "SQR"
                        | "SIN"
                        | "COS"
                        | "TAN"
                        | "ATN"
                        | "EXP"
                        | "LN"
                        | "LOG"
                        | "ROUND"
                        | "DEG"
                        | "RAD"
                        | "ACS"
                        | "ASN"
                        | "VAL"
                ) {
                    return true;
                }
                if let Some(array) = self.arrays.get(&upper) {
                    if array.is_float {
                        return true;
                    }
                }
                let key = upper.strip_prefix("FN").unwrap_or(&upper).replace('.', "_");
                self.float_fns.contains(&key)
            }
            _ => false,
        }
    }

    /// Whether a `^` operand must use the (deferred) float pow
    /// path: plain variables, fractional literals, float division
    /// and float-valued calls/FNs. Integral literals and % operands
    /// keep the integer pow path, matching the pre-float compiler.
    fn is_float_pow_operand(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Number(n) => n.fract() != 0.0,
            Expr::Var(_) => self.is_float_expr(expr),
            Expr::Unary(UnOp::Neg, inner) => self.is_float_pow_operand(inner),
            Expr::Binary(BinOp::Div, _, _) => true,
            Expr::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Pow, left, right) => {
                self.is_float_pow_operand(left) || self.is_float_pow_operand(right)
            }
            Expr::Call(name, args) => {
                let upper = name.to_ascii_uppercase();
                match upper.as_str() {
                    // ABS/SGN of an integer operand stay integer.
                    "ABS" | "SGN" => args.first().is_some_and(|a| self.is_float_pow_operand(a)),
                    "PI" | "INT" | "SQR" | "SIN" | "COS" | "TAN" | "ATN" | "EXP" | "LN" | "LOG"
                    | "ROUND" | "DEG" | "RAD" | "ACS" | "ASN" | "VAL" => true,
                    _ => {
                        if self.arrays.get(&upper).is_some_and(|array| array.is_float) {
                            return true;
                        }
                        let key = upper.strip_prefix("FN").unwrap_or(&upper).replace('.', "_");
                        self.float_fns.contains(&key)
                    }
                }
            }
            _ => false,
        }
    }

    /// Literal negative exponent: the integer pow path yields 0
    /// for negative exponents, so route these to float pow.
    fn is_negative_exponent(expr: &Expr) -> bool {
        match expr {
            Expr::Number(n) => *n < 0.0,
            Expr::Unary(UnOp::Neg, _) => true,
            _ => false,
        }
    }

    /// Literal exponent too large for the integer pow path
    /// (GP overflow wraps instead of reporting "Number too big").
    fn is_large_literal_exponent(expr: &Expr) -> bool {
        match expr {
            Expr::Number(n) => n.abs() > 18.0,
            Expr::Unary(UnOp::Neg, inner) => Self::is_large_literal_exponent(inner),
            _ => false,
        }
    }

    /// Sign-extends the low 32 bits of GP `reg` (BBC % wraparound).
    fn emit_wrap_i32(&mut self, reg: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9340_7C00 | (reg << 5) | reg,
                format!("sxtw x{}, w{}", reg, reg),
            ),
            // Arm32 registers are already 32 bits wide: the low
            // 32 bits are the whole register, so wrapping is a no-op
            // (an lsl/asr #16 pair would wrongly truncate to 16 bits).
            ArmMode::Arm32 => {}
        }
    }

    /// Loads a plain numeric variable's f64 bits into a GP pair
    /// (hi ignored on Arm64). Resolution mirrors emit_load_var_num.
    fn emit_load_var_bits(&mut self, lo: u32, hi: u32, name: &str) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.private_slots.get(&key).copied() {
            return self.emit_load_private_bits(lo, hi, offset);
        }
        if let Some(slot) = self.slots.get(&key).copied() {
            self.emit_load(lo, slot)?;
            if self.mode == ArmMode::Arm32 {
                self.emit_load(hi, slot + 1)?;
            }
            return Ok(());
        }
        if let Some(offset) = self.global_num_slots.get(&key).copied() {
            return self.emit_load_private_bits(lo, hi, offset);
        }
        Err(BasicError::new(format!(
            "ARM compiler: unknown variable {name}"
        )))
    }

    fn emit_store_var_bits(&mut self, lo: u32, hi: u32, name: &str) -> Result<()> {
        let key = name.to_ascii_uppercase();
        if let Some(offset) = self.private_slots.get(&key).copied() {
            return self.emit_store_private_bits(lo, hi, offset);
        }
        if let Some(slot) = self.slots.get(&key).copied() {
            self.emit_store(lo, slot)?;
            if self.mode == ArmMode::Arm32 {
                self.emit_store(hi, slot + 1)?;
            }
            return Ok(());
        }
        if let Some(offset) = self.global_num_slots.get(&key).copied() {
            return self.emit_store_private_bits(lo, hi, offset);
        }
        Err(BasicError::new("ARM compiler: variable"))
    }

    fn emit_load_private_bits(&mut self, lo: u32, hi: u32, offset: usize) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_load_private_num(lo, offset),
            ArmMode::Arm32 => {
                self.emit_adr(12, offset);
                self.emit_load_base(lo, 12)?;
                self.emit_add_imm(12, 12, 4)?;
                self.emit_load_base(hi, 12)
            }
        }
    }

    fn emit_store_private_bits(&mut self, lo: u32, hi: u32, offset: usize) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_store_private_num(lo, offset),
            ArmMode::Arm32 => {
                self.emit_adr(12, offset);
                self.emit_store_base(lo, 12)?;
                self.emit_add_imm(12, 12, 4)?;
                self.emit_store_base(hi, 12)
            }
        }
    }

    /// Evaluates `expr` as a float into FP register `dst`.
    /// Clobbers GP r0-r12 (via nested int evaluation) and FP
    /// pool temps above any caller-held temporaries.
    fn emit_expr_fp(&mut self, expr: &Expr, dst: u32) -> Result<()> {
        if !self.is_float_expr(expr) {
            self.emit_expr(expr, 0)?;
            if self.mode == ArmMode::Arm32 {
                // emit_conv_int_to_fp reads an i64 pair (r0, r1);
                // integer evaluation only guarantees r0, so sign-
                // extend it into r1 (hi = 0 or -1).
                self.emit_move(1, 0)?;
                self.emit_word(
                    0xE1A0_0000 | (31 << 7) | (2 << 5) | (1 << 12) | 1,
                    "asr r1, r1, #31",
                );
            }
            return self.emit_conv_int_to_fp(dst, 0, 1);
        }
        match expr {
            Expr::Number(n) => {
                if !n.is_finite() {
                    return Err(BasicError::new("ARM compiler: Number too big"));
                }
                self.emit_fp_load_const(dst, *n)
            }
            Expr::Var(name) => {
                let upper = name.to_ascii_uppercase();
                match upper.as_str() {
                    "PI" => self.emit_fp_load_const(dst, core::f64::consts::PI),
                    _ => {
                        self.emit_load_var_bits(9, 10, name)?;
                        self.emit_fmov_gp_fp(dst, 9, 10)
                    }
                }
            }
            Expr::Unary(UnOp::Neg, inner) => {
                self.emit_expr_fp(inner, dst)?;
                self.emit_fp_unary(0, dst, dst)
            }
            Expr::Binary(op, left, right) => match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                    // Right operand first: evaluating it may clobber
                    // FP d0 (int-expression delegates), which must
                    // not destroy a left operand already in dst.
                    let tmp = self.fp_temp_alloc()?;
                    let result = self.emit_expr_fp(right, tmp).and_then(|()| {
                        self.emit_expr_fp(left, dst)?;
                        if *op == BinOp::Div {
                            // Division by zero is a BASIC error, not
                            // IEEE infinity (matches hosted checks).
                            let zero = self.fp_scratches_except(tmp)?.0;
                            self.emit_fp_load_const(zero, 0.0)?;
                            self.emit_fp_cmp(tmp, zero);
                            let ok = self.new_label();
                            self.emit_fp_bcond(BinOp::Ne, ok, true)?; // ne => nonzero divisor
                            self.emit_raise_error("Division by zero", 18)?;
                            self.place_label(ok);
                        }
                        self.emit_fp_binop(*op, dst, dst, tmp)
                    });
                    self.fp_temp_free();
                    result
                }
                BinOp::Pow => {
                    let tmp = self.fp_temp_alloc()?;
                    let result = self.emit_expr_fp(right, tmp).and_then(|()| {
                        self.emit_expr_fp(left, dst)?;
                        self.emit_fp_pow(dst, tmp)
                    });
                    self.fp_temp_free();
                    result
                }
                _ => Err(BasicError::new(
                    "ARM compiler: float operator not native yet",
                )),
            },
            Expr::Call(name, args) => self.emit_call_fp(name, args, dst),
            _ => Err(BasicError::new(
                "ARM compiler: float expression not native yet",
            )),
        }
    }

    fn emit_call_fp(&mut self, name: &str, args: &[Expr], dst: u32) -> Result<()> {
        let upper = name.to_ascii_uppercase();
        if self.arrays.get(&upper).is_some_and(|array| array.is_float) {
            return self.emit_array_load_fp(name, args, dst);
        }
        match upper.as_str() {
            "PI" => {
                if !args.is_empty() {
                    return Err(BasicError::new("ARM compiler: PI takes 0 args"));
                }
                self.emit_fp_load_const(dst, core::f64::consts::PI)
            }
            "ABS" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: ABS takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                self.emit_fp_unary(1, dst, dst)
            }
            "SGN" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: SGN takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let zero = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(zero, 0.0)?;
                self.emit_fp_cmp(dst, zero);
                let pos = self.new_label();
                let done = self.new_label();
                self.emit_fp_bcond(BinOp::Gt, pos, true)?;
                self.emit_fp_bcond(BinOp::Eq, done, true)?; // eq => already 0.0 (or -0.0)
                self.emit_fp_load_const(dst, -1.0)?;
                self.emit_branch(done);
                self.place_label(pos);
                self.emit_fp_load_const(dst, 1.0)?;
                self.place_label(done);
                Ok(())
            }
            "INT" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: INT takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                self.emit_fp_floor(dst)
            }
            "ROUND" => {
                if args.is_empty() || args.len() > 2 {
                    return Err(BasicError::new("ARM compiler: ROUND takes 1 arg"));
                }
                // Hosted ROUND ignores the places argument (but
                // evaluates it); native keeps the BBC additive rule.
                if args.len() == 2 {
                    self.emit_expr(&args[1], 0)?;
                }
                self.emit_expr_fp(&args[0], dst)?;
                let half = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(half, 0.5)?;
                self.emit_fp_binop(BinOp::Add, dst, dst, half)?;
                self.emit_fp_floor(dst)
            }
            "SQR" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: SQR takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let zero = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(zero, 0.0)?;
                self.emit_fp_cmp(dst, zero);
                let ok = self.new_label();
                self.emit_fp_bcond(BinOp::Ge, ok, true)?; // ge
                self.emit_raise_error("Negative root", 21)?;
                self.place_label(ok);
                self.emit_fp_unary(2, dst, dst)
            }
            "DEG" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: DEG takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let tmp = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(tmp, 180.0 / core::f64::consts::PI)?;
                self.emit_fp_binop(BinOp::Mul, dst, dst, tmp)
            }
            "RAD" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: RAD takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let tmp = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(tmp, core::f64::consts::PI / 180.0)?;
                self.emit_fp_binop(BinOp::Mul, dst, dst, tmp)
            }
            "VAL" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: VAL takes 1 arg"));
                }
                self.emit_val_fp(&args[0], dst)
            }
            "SIN" | "COS" => {
                if args.len() != 1 {
                    return Err(BasicError::new(format!(
                        "ARM compiler: {upper} takes 1 arg"
                    )));
                }
                self.emit_expr_fp(&args[0], dst)?;
                self.emit_fp_sin_cos(dst, upper == "COS")
            }
            "TAN" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: TAN takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let tx = self.fp_temp_alloc()?;
                let result = (|| {
                    self.emit_fp_copy(tx, dst)?;
                    self.emit_fp_sin_cos(dst, false)?;
                    self.emit_fp_sin_cos(tx, true)?;
                    self.emit_fp_binop(BinOp::Div, dst, dst, tx)?;
                    self.emit_fp_raise_if_inf(dst, "Number too big", 20)
                })();
                self.fp_temp_free();
                result
            }
            "ATN" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: ATN takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                self.emit_fp_atan(dst)
            }
            "EXP" => {
                if args.len() != 1 {
                    return Err(BasicError::new("ARM compiler: EXP takes 1 arg"));
                }
                self.emit_expr_fp(&args[0], dst)?;
                self.emit_fp_exp(dst)?;
                self.emit_fp_raise_if_inf(dst, "Exp range", 24)
            }
            "LN" | "LOG" => {
                if args.len() != 1 {
                    return Err(BasicError::new(format!(
                        "ARM compiler: {upper} takes 1 arg"
                    )));
                }
                self.emit_expr_fp(&args[0], dst)?;
                let zero = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(zero, 0.0)?;
                self.emit_fp_cmp(dst, zero);
                let ok = self.new_label();
                self.emit_fp_bcond(BinOp::Gt, ok, true)?; // gt => valid
                self.emit_raise_error("Log range", 22)?;
                self.place_label(ok);
                self.emit_fp_ln(dst)?;
                if upper == "LOG" {
                    let sc = self.fp_scratches_except(dst)?.0;
                    self.emit_fp_load_const(sc, core::f64::consts::LN_10)?;
                    self.emit_fp_binop(BinOp::Div, dst, dst, sc)?;
                }
                Ok(())
            }
            "ASN" | "ACS" => {
                if args.len() != 1 {
                    return Err(BasicError::new(format!(
                        "ARM compiler: {upper} takes 1 arg"
                    )));
                }
                self.emit_expr_fp(&args[0], dst)?;
                // Domain |x| <= 1 (hosted reports "Negative root").
                let one = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(one, 1.0)?;
                self.emit_fp_cmp(dst, one);
                let ok1 = self.new_label();
                self.emit_fp_bcond(BinOp::Le, ok1, true)?;
                self.emit_raise_error("Negative root", 21)?;
                self.place_label(ok1);
                let negone = self.fp_scratches_except(dst)?.0;
                self.emit_fp_load_const(negone, -1.0)?;
                self.emit_fp_cmp(dst, negone);
                let ok2 = self.new_label();
                self.emit_fp_bcond(BinOp::Ge, ok2, true)?;
                self.emit_raise_error("Negative root", 21)?;
                self.place_label(ok2);
                self.emit_fp_asin(dst)?;
                if upper == "ACS" {
                    let sc = self.fp_scratches_except(dst)?.0;
                    self.emit_fp_load_const(sc, core::f64::consts::FRAC_PI_2)?;
                    self.emit_fp_binop(BinOp::Sub, dst, sc, dst)?;
                }
                Ok(())
            }
            _ => {
                // User FN returning float: bits arrive in the GP
                // result pair (r0 on Arm64, r0:r1 on Arm32).
                let key = upper.strip_prefix("FN").unwrap_or(&upper).replace('.', "_");
                if !self.float_fns.contains(&key) {
                    return Err(BasicError::new(format!(
                        "ARM compiler: unsupported float call {name}"
                    )));
                }
                let label = *self
                    .functions
                    .get(&key)
                    .ok_or_else(|| BasicError::new("ARM compiler: unsupported call"))?;
                let params = self.fn_params.get(&key).cloned().unwrap_or_default();
                let allocated = self.emit_call_args_mode(args, &params)?;
                self.emit_call(label);
                if !allocated.is_empty() {
                    // Preserve the GP result pair across reclaim.
                    self.emit_move(11, 0)?;
                    if self.mode == ArmMode::Arm32 {
                        self.emit_move(12, 1)?;
                    }
                    self.emit_reclaim_call_args(allocated)?;
                    self.emit_move(0, 11)?;
                    if self.mode == ArmMode::Arm32 {
                        self.emit_move(1, 12)?;
                    }
                }
                self.emit_fmov_gp_fp(dst, 0, 1)
            }
        }
    }

    /// Float VAL on a string expression: parses the hosted VAL
    /// grammar (spaces, sign, digits/fraction/exponent; invalid
    /// input yields 0) into FP `dst`.
    fn emit_val_fp(&mut self, source: &Expr, dst: u32) -> Result<()> {
        let is_allocated = self.is_allocated_string_expr(source);
        let saved_cursor = self.temp_cursor;
        let base = self.temp_base + self.temp_cursor;
        let ptr_slot = base;
        let len_slot = base + 1;
        if is_allocated {
            self.temp_cursor += 2;
        }
        self.emit_string_value_to(source, 1, 2)?; // ptr=1 len=2
        if is_allocated {
            self.emit_store(1, ptr_slot)?;
            self.emit_store(2, len_slot)?;
        }
        let result = self.emit_val_fp_regs(dst);
        if is_allocated {
            // FP result survives GP-clobbering reclaim untouched.
            self.emit_munmap_slots(ptr_slot, len_slot)?;
        }
        self.temp_cursor = saved_cursor;
        result
    }

    /// VAL parse with ptr/len in r1/r2 -> FP dst.
    /// Clobbers GP r0,r3-r12 and FP scratch regs except dst.
    fn emit_val_fp_regs(&mut self, dst: u32) -> Result<()> {
        let (t1, t2) = self.fp_scratches_except(dst)?;
        // r3=cursor r4=end r6=char r7=digit r9=state(0 lead,1 int,2 frac)
        // r10=frac count r11=exponent magnitude r0=sign(0/1) r5=exp sign(0/1)
        // r1=exponent digits seen. Sign must not live in r12:
        // emit_fp_load_const stages const addresses in r12.
        self.emit_move(3, 1)?;
        self.emit_move(4, 2)?;
        self.emit_add_regs(4, 4, 3);
        self.emit_fp_load_const(dst, 0.0)?;
        self.emit_imm(9, 0)?;
        self.emit_imm(10, 0)?;
        self.emit_imm(11, 0)?;
        self.emit_imm(0, 0)?;
        self.emit_imm(1, 0)?;
        self.emit_imm(5, 0)?;
        let loop_label = self.new_label();
        let scale_label = self.new_label();
        let frac_done = self.new_label();
        let exp_loop = self.new_label();
        let exp_done = self.new_label();
        let zero_result = self.new_label();
        let done_all = self.new_label();
        let load_char = |c: &mut Compiler| match c.mode {
            ArmMode::Arm64 => c.emit_word(0x3940_0066, "ldrb w6, [x3]"),
            ArmMode::Arm32 => c.emit_word(0xE5D3_6000, "ldrb r6, [r3]"),
        };
        self.place_label(loop_label);
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, scale_label); // ge => end of string
        load_char(self);
        // State 0: skip spaces/tabs, take optional sign (consuming it).
        let state0_done = self.new_label();
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(1, state0_done); // ne
        let skip_space = self.new_label();
        let consume_sign = self.new_label();
        self.emit_cmp_imm(6, 32);
        self.emit_bcond_label(0, skip_space); // eq space
        self.emit_cmp_imm(6, 9);
        self.emit_bcond_label(0, skip_space); // eq tab
        self.emit_cmp_imm(6, 10);
        self.emit_bcond_label(0, skip_space); // eq LF
        self.emit_cmp_imm(6, 13);
        self.emit_bcond_label(0, skip_space); // eq CR
        self.emit_cmp_imm(6, 45); // '-'
        self.emit_bcond_label(0, consume_sign);
        self.emit_cmp_imm(6, 43); // '+'
        self.emit_bcond_label(0, consume_sign);
        self.emit_imm(9, 1)?;
        self.emit_branch(state0_done);
        self.place_label(consume_sign);
        self.emit_cmp_imm(6, 45);
        let plus = self.new_label();
        self.emit_bcond_label(1, plus); // ne => '+'
        self.emit_imm(0, 1)?;
        self.place_label(plus);
        self.emit_imm(9, 1)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(loop_label);
        self.place_label(skip_space);
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(loop_label);
        self.place_label(state0_done);
        // '.' -> fraction state (once).
        let dot_done = self.new_label();
        self.emit_cmp_imm(6, 46); // '.'
        self.emit_bcond_label(1, dot_done); // ne
        self.emit_cmp_imm(9, 2);
        self.emit_bcond_label(0, dot_done); // eq => already fraction
        self.emit_imm(9, 2)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(loop_label);
        self.place_label(dot_done);
        // Digits.
        let digit_done = self.new_label();
        self.emit_cmp_imm(6, 48);
        self.emit_bcond_label(0xB, digit_done); // lt
        self.emit_cmp_imm(6, 57);
        self.emit_bcond_label(0xC, digit_done); // gt
        self.emit_sub_imm(7, 6, 48)?;
        self.emit_imm(8, 0)?;
        self.emit_conv_int_to_fp(t2, 7, 8)?;
        self.emit_fp_load_const(t1, 10.0)?;
        self.emit_fp_binop(BinOp::Mul, dst, dst, t1)?;
        self.emit_fp_binop(BinOp::Add, dst, dst, t2)?;
        self.emit_cmp_imm(9, 2);
        let not_frac = self.new_label();
        self.emit_bcond_label(1, not_frac); // ne
        self.emit_add_imm(10, 10, 1)?;
        self.place_label(not_frac);
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(loop_label);
        self.place_label(digit_done);
        // Exponent marker (only after at least one digit-ish state)?
        // Hosted VAL accepts "1e3" and also treats a bare "e" as end.
        self.emit_cmp_imm(6, 101); // 'e'
        let is_e = self.new_label();
        self.emit_bcond_label(0, is_e);
        self.emit_cmp_imm(6, 69); // 'E'
        self.emit_bcond_label(0, is_e);
        self.emit_branch(scale_label);
        self.place_label(is_e);
        self.emit_add_imm(3, 3, 1)?; // consume e/E
                                     // Optional exponent sign.
        let not_minus = self.new_label();
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, exp_loop); // ge => no sign char
        load_char(self);
        self.emit_cmp_imm(6, 45); // '-'
        self.emit_bcond_label(1, not_minus); // ne
        self.emit_imm(5, 1)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(exp_loop);
        self.place_label(not_minus);
        self.emit_cmp_imm(6, 43); // '+'
        self.emit_bcond_label(1, exp_loop); // ne => digit loop head
        self.emit_add_imm(3, 3, 1)?; // consume '+'
        self.place_label(exp_loop);
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, exp_done); // ge
        load_char(self);
        self.emit_cmp_imm(6, 48);
        self.emit_bcond_label(0xB, exp_done); // lt
        self.emit_cmp_imm(6, 57);
        self.emit_bcond_label(0xC, exp_done); // gt
        self.emit_sub_imm(7, 6, 48)?;
        self.emit_imm(1, 1)?; // exponent digit seen
        self.emit_imm(8, 10)?;
        self.emit_binop(BinOp::Mul, 11, 8)?;
        self.emit_add_regs(11, 11, 7);
        // Cap the exponent so huge exponents (input "1e99999")
        // cannot loop (or overflow r11) unboundedly; the finite
        // check below maps the resulting overflow to 0.
        let exp_cap_done = self.new_label();
        self.emit_imm(8, 10000)?;
        self.emit_cmp_reg(11, 8);
        self.emit_bcond_label(0xD, exp_cap_done); // le
        self.emit_imm(11, 10000)?;
        self.place_label(exp_cap_done);
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(exp_loop);
        self.place_label(exp_done);
        // An exponent marker with no digits ("1e", "1e+") is not a
        // valid number for the hosted whole-string VAL.
        self.emit_cmp_imm(1, 0);
        self.emit_bcond_label(0, zero_result); // eq => no exponent digits
        self.place_label(scale_label);
        // Whole-string validation (hosted VAL trims then parses):
        // only whitespace may remain unconsumed, else result is 0.
        let trail_loop = self.new_label();
        let trail_skip = self.new_label();
        let trail_ok = self.new_label();
        self.place_label(trail_loop);
        self.emit_cmp_reg(3, 4);
        self.emit_bcond_label(0xA, trail_ok); // ge => end
        load_char(self);
        self.emit_cmp_imm(6, 32);
        self.emit_bcond_label(0, trail_skip);
        self.emit_cmp_imm(6, 9);
        self.emit_bcond_label(0, trail_skip);
        self.emit_cmp_imm(6, 10);
        self.emit_bcond_label(0, trail_skip);
        self.emit_cmp_imm(6, 13);
        self.emit_bcond_label(0, trail_skip);
        self.emit_branch(zero_result);
        self.place_label(trail_skip);
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(trail_loop);
        self.place_label(trail_ok);
        // acc /= 10^frac_digits
        self.emit_fp_load_const(t1, 10.0)?;
        let frac_loop = self.new_label();
        self.place_label(frac_loop);
        self.emit_cmp_imm(10, 0);
        self.emit_bcond_label(0xD, frac_done); // le
        self.emit_fp_binop(BinOp::Div, dst, dst, t1)?;
        self.emit_sub_imm(10, 10, 1)?;
        self.emit_branch(frac_loop);
        self.place_label(frac_done);
        // Apply exponent: multiply or divide by 10^|exp|.
        let exp_apply_loop = self.new_label();
        let exp_apply_done = self.new_label();
        let exp_dec = self.new_label();
        self.place_label(exp_apply_loop);
        self.emit_cmp_imm(11, 0);
        self.emit_bcond_label(0xD, exp_apply_done); // le
        self.emit_cmp_imm(5, 0);
        let exp_div = self.new_label();
        self.emit_bcond_label(1, exp_div); // ne => negative exponent
        self.emit_fp_binop(BinOp::Mul, dst, dst, t1)?;
        self.emit_branch(exp_dec);
        self.place_label(exp_div);
        self.emit_fp_binop(BinOp::Div, dst, dst, t1)?;
        self.place_label(exp_dec);
        self.emit_sub_imm(11, 11, 1)?;
        self.emit_branch(exp_apply_loop);
        self.place_label(exp_apply_done);
        let sign_done = self.new_label();
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0, sign_done); // eq => positive
        self.emit_fp_unary(0, dst, dst)?;
        self.place_label(sign_done);
        // Hosted VAL maps non-finite results to 0.
        self.emit_fp_load_const(t1, f64::INFINITY)?;
        self.emit_fp_unary(1, t2, dst)?;
        self.emit_fp_cmp(t2, t1);
        self.emit_fp_bcond(BinOp::Ge, zero_result, true)?; // |x| >= inf
        self.emit_fp_cmp(dst, dst);
        self.emit_fp_bcond(BinOp::Ne, zero_result, true)?; // NaN
        self.emit_branch(done_all);
        self.place_label(zero_result);
        self.emit_fp_load_const(dst, 0.0)?;
        self.place_label(done_all);
        Ok(())
    }

    fn emit_expr(&mut self, expr: &Expr, reg: u32) -> Result<()> {
        if reg >= 8 {
            return Err(BasicError::new("ARM compiler: expression too deep"));
        }
        if self.is_float_expr(expr) {
            // Float value in an integer context: evaluate in FP
            // and truncate toward zero into the target register.
            self.emit_expr_fp(expr, 0)?;
            return self.emit_conv_fp_to_int(reg, 11, 0);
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
                if *op == BinOp::And {
                    self.branch_if(left, false_label, false)?;
                    self.branch_if(right, false_label, false)?;
                    self.emit_imm(0, -1)?;
                    self.emit_branch(done);
                    self.place_label(false_label);
                    self.emit_imm(0, 0)?;
                    self.place_label(done);
                } else {
                    let true_label = self.new_label();
                    self.branch_if(left, true_label, true)?;
                    self.branch_if(right, false_label, false)?;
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
                let fn_params = self.fn_params.get(&key).cloned().unwrap_or_default();
                let allocated_inputs = self.emit_call_args_mode(args, &fn_params)?;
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

    /// Loads a plain float array element into FP `dst`.
    fn emit_array_load_fp(&mut self, name: &str, args: &[Expr], dst: u32) -> Result<()> {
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
        // 8-byte elements on both modes: three doublings.
        for _ in 0..3 {
            self.emit_add_regs(0, 0, 0);
        }
        self.emit_array_base(&array, 2)?;
        self.emit_add_regs(2, 2, 0);
        self.emit_load_base(9, 2)?;
        if self.mode == ArmMode::Arm32 {
            self.emit_add_imm(2, 2, 4)?;
            self.emit_load_base(10, 2)?;
        }
        self.emit_fmov_gp_fp(dst, 9, 10)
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
        let shifts = numeric_shifts
            + usize::from(key.ends_with('$') || (array.is_float && self.mode == ArmMode::Arm32));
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
        if array.is_float {
            // Address first (preserved in a temp slot across the
            // FP evaluation), then store the f64 bit pair.
            let base = self.temp_cursor;
            let addr_slot = self.temp_base + base;
            self.temp_cursor += 1;
            self.emit_array_element_address(name, indices, 2)?;
            self.emit_store(2, addr_slot)?;
            self.emit_expr_fp(value, 0)?;
            self.emit_fmov_fp_gp(9, 10, 0)?;
            self.emit_load(2, addr_slot)?;
            self.temp_cursor = base;
            self.emit_store_base(9, 2)?;
            if self.mode == ArmMode::Arm32 {
                self.emit_add_imm(2, 2, 4)?;
                self.emit_store_base(10, 2)?;
            }
            return Ok(());
        }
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

    /// Stages call arguments into argument registers by parameter
    /// kind: $ params take a ptr+len pair, plain (float) params
    /// take the f64 bit pattern (one GP register on Arm64, a pair
    /// on Arm32), % params one integer register. Missing/short
    /// param lists default to integer staging.
    fn emit_call_args_mode(
        &mut self,
        args: &[Expr],
        params: &[String],
    ) -> Result<Vec<(usize, usize)>> {
        let kind = |i: usize| -> u8 {
            match params.get(i) {
                Some(p) if p.ends_with('$') => 0,
                Some(p) if p.ends_with('%') => 1,
                Some(_) => 2,
                None => 1,
            }
        };
        let arm32 = self.mode == ArmMode::Arm32;
        let width = |k: u8| -> u32 {
            if k == 0 || (k == 2 && arm32) {
                2
            } else {
                1
            }
        };
        let mut allocated_string_slots = Vec::new();
        let has_calls = args.iter().any(contains_call);
        let has_allocated_strings = args.iter().any(|arg| self.is_allocated_string_expr(arg));
        if has_calls || has_allocated_strings {
            let base = self.temp_cursor;
            for (i, arg) in args.iter().enumerate() {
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
                } else if kind(i) == 2 {
                    self.emit_expr_fp(arg, 0)?;
                    self.emit_fmov_fp_gp(0, 1, 0)?;
                    let slot = self.temp_base + self.temp_cursor;
                    self.temp_cursor += 1;
                    self.emit_store(0, slot)?;
                    if self.mode == ArmMode::Arm32 {
                        let slot2 = self.temp_base + self.temp_cursor;
                        self.temp_cursor += 1;
                        self.emit_store(1, slot2)?;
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
            for (i, arg) in args.iter().enumerate() {
                if self.is_string_expr(arg) {
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                } else if kind(i) == 2 {
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                    if self.mode == ArmMode::Arm32 {
                        self.emit_load(reg, self.temp_base + base + si)?;
                        reg += 1;
                        si += 1;
                    }
                } else {
                    self.emit_load(reg, self.temp_base + base + si)?;
                    reg += 1;
                    si += 1;
                }
            }
            self.temp_cursor = base;
        } else {
            let mut reg = 0u32;
            for (i, arg) in args.iter().enumerate() {
                if self.is_string_expr(arg) {
                    self.emit_string_value_to(arg, reg, reg + 1)?;
                    reg += 2;
                } else if kind(i) == 2 {
                    self.emit_expr_fp(arg, 0)?;
                    self.emit_fmov_fp_gp(reg, reg + 1, 0)?;
                    reg += width(2);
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
        for (slot_off, target_off, as_float) in self.data_addr_fixups.clone() {
            let va = elf_base + header_len + code_len as u64 + target_off as u64;
            if as_float {
                let bits = (va as f64).to_bits();
                self.data[slot_off..slot_off + 8].copy_from_slice(&bits.to_le_bytes());
            } else {
                let bytes = va.to_le_bytes();
                self.data[slot_off..slot_off + slot_size].copy_from_slice(&bytes[..slot_size]);
            }
        }
        let data = std::mem::take(&mut self.data);
        self.bytes.extend(data);
        Ok(())
    }

    fn emit_print(&mut self, items: &[PrintItem], newline: bool) -> Result<()> {
        for (index, item) in items.iter().enumerate() {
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
                Expr::Call(name, args)
                    if name.eq_ignore_ascii_case("TAB") && (args.len() == 1 || args.len() == 2) =>
                {
                    self.emit_tab(args)?;
                }
                Expr::Call(name, args) if name.eq_ignore_ascii_case("CHR$") && args.len() == 1 => {
                    self.emit_expr(&args[0], 0)?;
                    self.emit_print_chr()?;
                }
                expr if self.is_string_expr(expr) => {
                    self.emit_string_value(expr)?; // ptr in 1, len in 2
                    self.emit_write()?;
                }
                expr if self.is_float_expr(expr) => {
                    self.emit_expr_fp(expr, 0)?;
                    self.emit_float_to_string(false)?;
                    if index == 0 {
                        self.emit_width_pad()?;
                    }
                    self.emit_write()?;
                }
                expr => {
                    self.emit_expr(expr, 0)?;
                    self.emit_print_int(index == 0)?;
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
        let (abs_col_offset, abs_row_offset) = self.ensure_output_tracking();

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
        self.emit_adr(6, abs_col_offset);
        self.emit_adr(7, abs_row_offset);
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
        // Absolute tracking: row++, column = 0.
        self.emit_load_base(5, 7)?;
        self.emit_add_imm(5, 5, 1)?;
        self.emit_store_base(5, 7)?;
        self.emit_imm(5, 0)?;
        self.emit_store_base(5, 6)?;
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
        self.emit_load_base(5, 6)?;
        self.emit_add_imm(5, 5, 1)?;
        self.emit_store_base(5, 6)?;
        self.place_label(advance);
        self.emit_add_imm(1, 1, 1)?;
        self.emit_sub_imm(2, 2, 1)?;
        self.emit_branch(scan);
        self.place_label(scan_done);
        Ok(())
    }

    /// BBC TAB(x[,y]) in PRINT: pad with spaces to column x; if
    /// already past x, emit a newline first. With two args, first
    /// move down to row y (forward only in this text stream).
    /// Loop counters live in r12, which emit_write preserves.
    fn emit_tab(&mut self, args: &[Expr]) -> Result<()> {
        let space_offset = self.data.len();
        self.data.push(b' ');
        let nl_offset = self.data.len();
        self.data.push(b'\n');
        let (abs_col_offset, abs_row_offset) = self.ensure_output_tracking();
        let col_slot = self.temp_base + self.temp_cursor;
        self.temp_cursor += 1;
        // Target column (clamped >= 0) into the temp slot.
        self.emit_expr(&args[0], 0)?;
        let clamp_done = self.new_label();
        self.emit_cmp_imm(0, 0);
        self.emit_bcond_label(0xA, clamp_done); // ge
        self.emit_imm(0, 0)?;
        self.place_label(clamp_done);
        self.emit_store(0, col_slot)?;
        if args.len() == 2 {
            // Row: eval target row -> r0; if > current row, emit
            // the difference in newlines.
            self.emit_expr(&args[1], 0)?;
            let clamp2_done = self.new_label();
            self.emit_cmp_imm(0, 0);
            self.emit_bcond_label(0xA, clamp2_done); // ge
            self.emit_imm(0, 0)?;
            self.place_label(clamp2_done);
            self.emit_adr(7, abs_row_offset);
            self.emit_load_base(7, 7)?; // current row in r7
            self.emit_sub_regs(12, 0, 7); // diff in r12
            let row_loop = self.new_label();
            let row_done = self.new_label();
            self.place_label(row_loop);
            self.emit_cmp_imm(12, 0);
            self.emit_bcond_label(0xD, row_done); // le
            self.emit_adr(1, nl_offset);
            self.emit_imm(2, 1)?;
            self.emit_write()?;
            self.emit_sub_imm(12, 12, 1)?;
            self.emit_branch(row_loop);
            self.place_label(row_done);
        }
        // Column: current absolute column in r6, target in r7.
        self.emit_adr(6, abs_col_offset);
        self.emit_load_base(6, 6)?;
        self.emit_load(7, col_slot)?;
        let tab_done = self.new_label();
        let pad_forward = self.new_label();
        let pad_loop = self.new_label();
        self.emit_cmp_reg(7, 6);
        self.emit_bcond_label(0, tab_done); // eq => already there
        self.emit_bcond_label(0xC, pad_forward); // gt => pad forward
                                                 // Past the target: newline, then pad to the target column.
        self.emit_adr(1, nl_offset);
        self.emit_imm(2, 1)?;
        self.emit_write()?;
        self.emit_load(12, col_slot)?; // count = target (col now 0)
        self.emit_branch(pad_loop);
        self.place_label(pad_forward);
        self.emit_sub_regs(12, 7, 6); // count = target - current
        self.place_label(pad_loop);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0xD, tab_done); // le
        self.emit_adr(1, space_offset);
        self.emit_imm(2, 1)?;
        self.emit_write()?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(pad_loop);
        self.place_label(tab_done);
        self.temp_cursor -= 1;
        Ok(())
    }

    fn emit_print_int(&mut self, pad_first: bool) -> Result<()> {
        match self.mode {
            ArmMode::Arm64 => self.emit_print_int_arm64(pad_first),
            ArmMode::Arm32 => self.emit_print_int_arm32(pad_first),
        }
    }

    fn emit_print_int_arm64(&mut self, pad_first: bool) -> Result<()> {
        self.emit_int_to_string()?; // ptr in 1, len in 2
        if pad_first {
            self.emit_width_pad()?;
        }
        self.emit_write()
    }

    fn emit_print_int_arm32(&mut self, pad_first: bool) -> Result<()> {
        self.emit_int_to_string()?;
        if pad_first {
            self.emit_width_pad()?;
        }
        self.emit_write()
    }

    /// Pads the formatted number in r1/r2 to the @% width byte
    /// (hosted PRINT pads only the first numeric field). Writes
    /// (width-len) spaces from a static buffer before the number;
    /// ptr/len are restored afterwards for the caller's write.
    fn emit_width_pad(&mut self) -> Result<()> {
        let buf_offset = self.data.len();
        self.data.extend_from_slice(&[b' '; 256]);
        let at_off = self.ensure_at_pct_slot()?;
        let slot = self.temp_base + self.temp_cursor;
        self.temp_cursor += 2;
        self.emit_store(1, slot)?;
        self.emit_store(2, slot + 1)?;
        self.emit_load_private_num(3, at_off)?;
        self.emit_gp_and_imm_mask(3, 3, 0xFF); // width
        self.emit_sub_regs(4, 3, 2); // pad = width - len
        let done = self.new_label();
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0xD, done); // le => no padding
        self.emit_adr(1, buf_offset);
        self.emit_imm(5, 256)?;
        self.emit_add_regs(1, 1, 5);
        self.emit_sub_regs(1, 1, 4);
        self.emit_move(2, 4)?;
        self.emit_write()?;
        self.place_label(done);
        self.emit_load(1, slot)?;
        self.emit_load(2, slot + 1)?;
        self.temp_cursor -= 2;
        Ok(())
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

    /// Arm32-only signed i64 (lo in r7, hi in r8) -> decimal text,
    /// ptr in r1, len in r2 (like emit_int_to_string, whose input
    /// is a single 32-bit register). Used by the float fast path,
    /// where values up to 1e12 exceed i32. Magnitude is taken as
    /// unsigned after negating the pair, so i64::MIN also works.
    /// Clobbers GP r0, r3-r12.
    fn emit_i64_to_string_arm32(&mut self) -> Result<()> {
        debug_assert!(self.mode == ArmMode::Arm32);
        let data_offset = self.data.len();
        self.data.extend_from_slice(&[0; 40]);
        let is_neg = self.new_label();
        let digits = self.new_label();
        let loop_div = self.new_label();
        let has_digits = self.new_label();
        let no_minus = self.new_label();
        // r7=lo r8=hi r4=sign r5=cursor r6=end r12=10 (in loop)
        self.emit_adr(6, data_offset + 40);
        self.emit_move(5, 6)?;
        self.emit_imm(4, 0)?;
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(0xB, is_neg); // lt
        self.emit_branch(digits);
        self.place_label(is_neg);
        self.emit_imm(4, 1)?;
        self.emit_imm(10, 0)?;
        self.emit_word(0xE050_0000 | (10 << 16) | (7 << 12) | 7, "subs r7, r10, r7");
        self.emit_word(0xE0C0_0000 | (10 << 16) | (8 << 12) | 8, "sbc r8, r10, r8");
        self.place_label(digits);
        self.emit_cmp_imm(7, 0);
        self.emit_bcond_label(1, loop_div); // ne
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(1, loop_div); // ne
        self.emit_cmp_reg(5, 6);
        self.emit_bcond_label(1, has_digits); // ne => already have digits
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(3, b'0' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_branch(has_digits);
        self.place_label(loop_div);
        self.emit_imm(12, 10)?;
        // Divide the 64-bit pair (r8:r7) by 10 in 16-bit limbs:
        // q_hi = hi/10, then (rem_hi<<16 | lo>>16)/10, then
        // (rem_mid<<16 | lo&0xFFFF)/10; the last remainder is the
        // decimal digit.
        self.emit_udiv(9, 8, 12); // q_hi
        self.emit_msub(3, 9, 12, 8); // rem_hi
        self.emit_word(
            0xE1A0_0000 | (16 << 7) | (1 << 5) | (10 << 12) | 7,
            "lsr r10, r7, #16",
        );
        self.emit_word(0xE1A0_0000 | (16 << 7) | (11 << 12) | 3, "lsl r11, r3, #16");
        self.emit_word(
            0xE180_0000 | (11 << 16) | (11 << 12) | 10,
            "orr r11, r11, r10",
        );
        self.emit_udiv(10, 11, 12); // q_mid
        self.emit_msub(3, 10, 12, 11); // rem_mid
        self.emit_word(0xE1A0_0000 | (16 << 7) | (11 << 12) | 7, "lsl r11, r7, #16");
        self.emit_word(
            0xE1A0_0000 | (16 << 7) | (1 << 5) | (11 << 12) | 11,
            "lsr r11, r11, #16",
        );
        self.emit_word(0xE1A0_0000 | (16 << 7) | (3 << 12) | 3, "lsl r3, r3, #16");
        self.emit_word(
            0xE180_0000 | (11 << 16) | (11 << 12) | 3,
            "orr r11, r11, r3",
        );
        self.emit_udiv(0, 11, 12); // q_lo16
        self.emit_msub(3, 0, 12, 11); // digit
        self.emit_add_imm(3, 3, b'0' as u32)?;
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_strb_r(3, 5);
        self.emit_word(
            0xE1A0_0000 | (16 << 7) | (10 << 12) | 10,
            "lsl r10, r10, #16",
        );
        self.emit_word(0xE180_0000 | (10 << 16) | (10 << 12), "orr r10, r10, r0");
        self.emit_move(7, 10)?;
        self.emit_move(8, 9)?;
        self.emit_cmp_imm(7, 0);
        self.emit_bcond_label(1, loop_div); // ne
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(1, loop_div); // ne
        self.place_label(has_digits);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, no_minus); // eq
        self.emit_sub_imm(5, 5, 1)?;
        self.emit_imm(3, b'-' as i64)?;
        self.emit_strb_r(3, 5);
        self.place_label(no_minus);
        self.emit_sub_regs(2, 6, 5);
        self.emit_move(1, 5)?;
        Ok(())
    }

    fn emit_ldrb_r(&mut self, dst: u32, base: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x3940_0000 | (base << 5) | dst,
                format!("ldrb w{}, [x{}]", dst, base),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE5D0_0000 | (base << 16) | (dst << 12),
                format!("ldrb r{}, [r{}]", dst, base),
            ),
        }
    }

    fn emit_strb_r(&mut self, src: u32, base: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x3900_0000 | (base << 5) | src,
                format!("strb w{}, [x{}]", src, base),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE5C0_0000 | (base << 16) | (src << 12),
                format!("strb r{}, [r{}]", src, base),
            ),
        }
    }

    fn emit_udiv(&mut self, rd: u32, rn: u32, rm: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9AC0_0800 | (rm << 16) | (rn << 5) | rd,
                format!("udiv x{}, x{}, x{}", rd, rn, rm),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE730_F010 | (rd << 16) | (rm << 8) | rn,
                format!("udiv r{}, r{}, r{}", rd, rn, rm),
            ),
        }
    }

    /// rd = ra - rn*rm (mls/msub).
    fn emit_msub(&mut self, rd: u32, rn: u32, rm: u32, ra: u32) {
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0x9B00_8000 | (rm << 16) | (ra << 10) | (rn << 5) | rd,
                format!("msub x{}, x{}, x{}, x{}", rd, rn, rm, ra),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE060_0090 | (rd << 16) | (ra << 12) | (rm << 8) | rn,
                format!("mls r{}, r{}, r{}, r{}", rd, rn, rm, ra),
            ),
        }
    }

    /// Formats FP d0 as BBC number text honouring @% (precision
    /// byte, G/E/F format byte), as the hosted formatter does;
    /// for STR$ (`str_context`) @% applies only when its byte 3
    /// is set, otherwise the G9 default is used. Width padding
    /// is not applied (documented divergence). Into a per-site
    /// buffer. Output: ptr in r1, len in r2 (like
    /// emit_int_to_string). Clobbers GP r3-r12 and FP d1-d3.
    /// Precision is capped at 11 significant digits (G/F) or 12
    /// fraction digits (E); F format requires |x|*10^prec < 1e18.
    fn emit_float_to_string(&mut self, str_context: bool) -> Result<()> {
        let buf_offset = self.data.len();
        self.data.extend_from_slice(&[0; 512]);
        // GP plan: r4=sign r5=cursor r6=base r7=e10 r8=counter
        // r9=rounded value r10=digit base/scratch r11=digit cursor r12=10
        let no_sign = self.new_label();
        let nonzero = self.new_label();
        let zero_write = self.new_label();
        let loop_ge10 = self.new_label();
        let check_lt1 = self.new_label();
        let scaled_ready = self.new_label();
        let loop8 = self.new_label();
        let scaled_done = self.new_label();
        let skip_adj = self.new_label();
        let loop9 = self.new_label();
        let digits_done = self.new_label();
        let e_notation = self.new_label();
        let frac_scan = self.new_label();
        let frac_write = self.new_label();
        let frac_out = self.new_label();
        let e_frac_write = self.new_label();
        let e_frac_all = self.new_label();
        let e_frac_all_loop = self.new_label();
        let zero_g = self.new_label();
        let e_zero_sign_neg = self.new_label();
        let e_zero_sign_done = self.new_label();
        let e_zero_loop = self.new_label();
        let e_zero_done = self.new_label();
        let e_exp_write = self.new_label();
        let exp_first_done = self.new_label();
        let finish = self.new_label();

        let float_path = self.new_label();
        let int_done = self.new_label();
        let f_path = self.new_label();
        // ---- @% dispatch: compute effective (prec, fmt) and spill
        // them plus the significant-digit count S for later phases.
        // Spill slots: buf+52 = S, buf+53 = fmt, buf+54 = prec.
        // GP here: r9 = @% value, r10 = fmt, r11 = byte3, then
        // r9 = prec. d0 is preserved throughout.
        {
            let at_off = self.ensure_at_pct_slot()?;
            self.emit_load_private_num(9, at_off)?;
            // fmt = (pct >> 16) & 0xFF -> r10
            self.emit_lsr_imm(10, 9, 16);
            self.emit_gp_and_imm_mask(10, 10, 0xFF);
            // byte3 -> r11
            self.emit_lsr_imm(11, 9, 24);
            self.emit_gp_and_imm_mask(11, 11, 0xFF);
            // prec byte -> r9 (0 means 9)
            self.emit_lsr_imm(9, 9, 8);
            self.emit_gp_and_imm_mask(9, 9, 0xFF);
            let prec_done = self.new_label();
            self.emit_cmp_imm(9, 0);
            self.emit_bcond_label(1, prec_done); // ne
            self.emit_imm(9, 9)?;
            self.place_label(prec_done);
            if str_context {
                // STR$ honours @% only when byte 3 is set.
                let keep = self.new_label();
                self.emit_cmp_imm(11, 0);
                self.emit_bcond_label(1, keep); // ne => honoured
                self.emit_imm(9, 9)?;
                self.emit_imm(10, 0)?;
                self.place_label(keep);
            }
            // Clamp prec: cap = 12 for E, else 11 (G prec is also
            // at least 1 by construction: byte 0 mapped to 9 above).
            let cap_done = self.new_label();
            let prec_ok = self.new_label();
            self.emit_imm(11, 11)?;
            self.emit_cmp_imm(10, 1);
            self.emit_bcond_label(1, cap_done); // ne => cap stays 11
            self.emit_imm(11, 12)?;
            self.place_label(cap_done);
            self.emit_cmp_reg(9, 11);
            self.emit_bcond_label(0xD, prec_ok); // le
            self.emit_move(9, 11)?;
            self.place_label(prec_ok);
            // spill prec (buf+54), fmt (buf+53)
            self.emit_adr(11, buf_offset + 54);
            self.emit_strb_r(9, 11);
            self.emit_sub_imm(11, 11, 1)?;
            self.emit_strb_r(10, 11);
            // S (significant digits) = prec for G and E alike
            // (E fraction digits = prec-1), spilled at buf+52.
            self.emit_sub_imm(11, 11, 1)?;
            self.emit_strb_r(9, 11);
            // Branch: F -> f_path; E -> float_path (skip int fast
            // path); G -> int fast path below.
            self.emit_cmp_imm(10, 2);
            self.emit_bcond_label(0, f_path); // eq => F
            self.emit_cmp_imm(10, 0);
            self.emit_bcond_label(1, float_path); // ne => E (skip fast path)
        }
        // Hosted fast path (G format only): integral values below
        // 1e12 print as plain integers.
        self.emit_fp_unary(1, 1, 0)?;
        self.emit_fp_load_const(2, 1e12)?;
        self.emit_fp_cmp(1, 2);
        self.emit_fp_bcond(BinOp::Ge, float_path, true)?; // ge => float path
        self.emit_conv_fp_to_int(9, 10, 0)?;
        // Arm32 emit_conv_int_to_fp negates the pair in place, so
        // stage the value before the round-trip: r0 for the Arm64
        // i64 printer, and (r7, r8) for the Arm32 i64 printer
        // (r0/r2/r3 shuffles in the conversion never touch r7/r8,
        // and floats up to 1e12 exceed i32).
        self.emit_move(0, 9)?;
        self.emit_move(7, 9)?;
        self.emit_move(8, 10)?;
        self.emit_conv_int_to_fp(1, 9, 10)?;
        self.emit_fp_cmp(0, 1);
        self.emit_fp_bcond(BinOp::Ne, float_path, true)?; // ne => not integral
        match self.mode {
            ArmMode::Arm64 => self.emit_int_to_string()?,
            ArmMode::Arm32 => self.emit_i64_to_string_arm32()?,
        }
        self.emit_branch(int_done);
        self.place_label(float_path);
        self.emit_adr(6, buf_offset);
        self.emit_move(5, 6)?;
        // d1 = |d0|; sign flag if d0 != d1
        self.emit_fp_unary(1, 1, 0)?;
        self.emit_fp_cmp(0, 1);
        self.emit_imm(4, 0)?;
        self.emit_fp_bcond(BinOp::Eq, no_sign, true)?;
        self.emit_imm(4, 1)?;
        self.place_label(no_sign);
        // Zero?
        self.emit_fp_load_const(2, 0.0)?;
        self.emit_fp_cmp(1, 2);
        self.emit_fp_bcond(BinOp::Ne, nonzero, true)?;
        // E format zero: sign from bits, "0[.000]E0" (no trim).
        self.emit_adr(3, buf_offset + 53);
        self.emit_ldrb_r(3, 3);
        self.emit_cmp_imm(3, 1);
        self.emit_bcond_label(1, zero_g); // ne => G zero below
        self.emit_fmov_fp_gp(3, 2, 0)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_lsr_imm(3, 3, 63);
                self.emit_cmp_imm(3, 0);
                self.emit_bcond_label(1, e_zero_sign_neg); // ne
            }
            ArmMode::Arm32 => {
                self.emit_cmp_imm(2, 0);
                self.emit_bcond_label(0xB, e_zero_sign_neg); // lt
            }
        }
        self.emit_branch(e_zero_sign_done);
        self.place_label(e_zero_sign_neg);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(e_zero_sign_done);
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        // (prec-1) fraction zeros after a point, if any.
        self.emit_adr(3, buf_offset + 54);
        self.emit_ldrb_r(9, 3);
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0xD, e_zero_done); // le => no fraction
        self.emit_imm(3, b'.' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(e_zero_loop);
        self.emit_imm(3, b'0' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(1, e_zero_loop); // ne
        self.place_label(e_zero_done);
        self.emit_imm(9, b'E' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_branch(finish);
        self.place_label(zero_g);
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, zero_write);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(zero_write);
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_branch(finish);
        self.place_label(nonzero);
        // Normalize d1 into [1,10), tracking decimal exponent r7.
        self.emit_imm(7, 0)?;
        self.emit_fp_load_const(2, 10.0)?;
        self.place_label(loop_ge10);
        self.emit_fp_cmp(1, 2);
        self.emit_fp_bcond(BinOp::Lt, check_lt1, true)?; // lt
        self.emit_fp_binop(BinOp::Div, 1, 1, 2)?;
        self.emit_add_imm(7, 7, 1)?;
        self.emit_branch(loop_ge10);
        self.place_label(check_lt1);
        self.emit_fp_load_const(3, 1.0)?;
        self.emit_fp_cmp(1, 3);
        self.emit_fp_bcond(BinOp::Ge, scaled_ready, true)?; // ge
        self.emit_fp_binop(BinOp::Mul, 1, 1, 2)?;
        self.emit_sub_imm(7, 7, 1)?;
        self.emit_branch(check_lt1);
        self.place_label(scaled_ready);
        // d1 *= 10^(S-1); r12 counts down from the S spill slot
        // (the loop body has no constant loads, so r12 survives).
        self.emit_adr(3, buf_offset + 52);
        self.emit_ldrb_r(12, 3);
        self.emit_sub_imm(12, 12, 1)?;
        self.place_label(loop8);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0xD, scaled_done); // le
        self.emit_fp_binop(BinOp::Mul, 1, 1, 2)?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(loop8);
        self.place_label(scaled_done);
        // Rounded scaled value in GP pair (r9, r10), adjusted to
        // stay below 10^S (threshold built in FP d3 by an S-loop).
        self.emit_fp_load_const(3, 0.5)?;
        self.emit_fp_binop(BinOp::Add, 1, 1, 3)?;
        self.emit_fp_load_const(3, 1.0)?;
        self.emit_adr(12, buf_offset + 52);
        self.emit_ldrb_r(12, 12);
        let thr_loop = self.new_label();
        let thr_done = self.new_label();
        self.place_label(thr_loop);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0xD, thr_done); // le
        self.emit_fp_binop(BinOp::Mul, 3, 3, 2)?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(thr_loop);
        self.place_label(thr_done);
        self.emit_fp_cmp(1, 3);
        self.emit_fp_bcond(BinOp::Lt, skip_adj, true)?;
        self.emit_fp_binop(BinOp::Div, 1, 1, 2)?;
        self.emit_add_imm(7, 7, 1)?;
        self.place_label(skip_adj);
        self.emit_conv_fp_to_int(9, 10, 1)?;
        // Extract S digits backward into buf+41-S..buf+40.
        self.emit_adr(11, buf_offset + 40);
        self.emit_adr(3, buf_offset + 52);
        self.emit_ldrb_r(8, 3); // r8 = S countdown
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(12, 10)?;
                self.place_label(loop9);
                self.emit_cmp_imm(8, 0);
                self.emit_bcond_label(0xD, digits_done); // le
                self.emit_udiv(10, 9, 12);
                self.emit_msub(3, 10, 12, 9);
                self.emit_add_imm(3, 3, b'0' as u32)?;
                self.emit_strb_r(3, 11);
                self.emit_move(9, 10)?;
                self.emit_sub_imm(11, 11, 1)?;
                self.emit_sub_imm(8, 8, 1)?;
                self.emit_branch(loop9);
            }
            ArmMode::Arm32 => {
                self.emit_imm(12, 10)?;
                self.place_label(loop9);
                self.emit_cmp_imm(8, 0);
                self.emit_bcond_label(0xD, digits_done); // le
                                                         // Divide the 64-bit pair (r9:r10) by 10 in 16-bit
                                                         // limbs; temps r0=q_hi r1=q_mid r2=n2/digit r3=scratch.
                self.emit_udiv(0, 10, 12);
                self.emit_msub(3, 0, 12, 10);
                self.emit_lsr_imm(1, 9, 16);
                self.emit_lsl_imm(3, 3, 16);
                self.emit_gp_orr_reg(3, 3, 1);
                self.emit_udiv(1, 3, 12);
                self.emit_msub(3, 1, 12, 3);
                self.emit_lsl_imm(2, 9, 16);
                self.emit_lsr_imm(2, 2, 16);
                self.emit_lsl_imm(3, 3, 16);
                self.emit_gp_orr_reg(2, 2, 3);
                self.emit_udiv(3, 2, 12);
                self.emit_lsl_imm(1, 1, 16);
                self.emit_gp_orr_reg(1, 1, 3);
                self.emit_msub(2, 3, 12, 2);
                self.emit_add_imm(2, 2, b'0' as u32)?;
                self.emit_strb_r(2, 11);
                self.emit_sub_imm(11, 11, 1)?;
                self.emit_move(9, 1)?;
                self.emit_move(10, 0)?;
                self.emit_sub_imm(8, 8, 1)?;
                self.emit_branch(loop9);
            }
        }
        self.place_label(digits_done);
        // Digit base = buf+41-S.
        self.emit_adr(10, buf_offset + 41);
        self.emit_adr(3, buf_offset + 52);
        self.emit_ldrb_r(3, 3);
        self.emit_sub_regs(10, 10, 3);
        // Forced E format?
        self.emit_adr(3, buf_offset + 53);
        self.emit_ldrb_r(3, 3);
        self.emit_cmp_imm(3, 1);
        self.emit_bcond_label(0, e_notation); // eq => E format
                                              // Notation: E when e10 < -4 or e10 >= S.
        self.emit_imm(3, -4)?;
        self.emit_cmp_reg(7, 3);
        self.emit_bcond_label(0xB, e_notation); // lt
        self.emit_adr(12, buf_offset + 52);
        self.emit_ldrb_r(12, 12);
        self.emit_cmp_reg(7, 12);
        self.emit_bcond_label(0xA, e_notation); // ge
                                                // LAST = S-1 in r12 for the scan loops below.
        self.emit_sub_imm(12, 12, 1)?;
        // Fixed notation: integer part has e10+1 digits (r8).
        self.emit_add_imm(8, 7, 1)?;
        self.emit_cmp_imm(4, 0);
        let no_sign2 = self.new_label();
        self.emit_bcond_label(0, no_sign2);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(no_sign2);
        // int_digits (r8) <= 0: write "0." + leading zeros + digits.
        let int_part = self.new_label();
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(0xC, int_part); // gt => normal int part
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_imm(9, b'.' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xCB00_03E0 | (8 << 16) | 9, "neg x9, x8"),
            ArmMode::Arm32 => self.emit_word(0xE260_0000 | (8 << 16) | (9 << 12), "rsb r9, r8, #0"),
        }
        let zero_loop = self.new_label();
        let zeros_done = self.new_label();
        self.place_label(zero_loop);
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0xD, zeros_done); // le
        self.emit_imm(7, b'0' as i64)?;
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_branch(zero_loop);
        self.place_label(zeros_done);
        self.emit_move(9, 12)?; // LAST
        let scan2 = self.new_label();
        let write_all = self.new_label();
        self.place_label(scan2);
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0, write_all); // eq => digit 0 is last
        self.emit_add_regs(11, 10, 9);
        self.emit_ldrb_r(7, 11);
        self.emit_cmp_imm(7, b'0' as u32);
        self.emit_bcond_label(1, write_all); // ne
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_branch(scan2);
        self.place_label(write_all);
        self.emit_imm(11, 0)?;
        let write_all_loop = self.new_label();
        self.place_label(write_all_loop);
        self.emit_add_regs(7, 10, 11);
        self.emit_ldrb_r(7, 7);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(11, 11, 1)?;
        self.emit_cmp_reg(11, 9);
        self.emit_bcond_label(0xD, write_all_loop); // le
        self.emit_branch(finish);
        self.place_label(int_part);
        self.emit_imm(9, 0)?;
        let int_loop = self.new_label();
        self.place_label(int_loop);
        self.emit_cmp_reg(9, 8);
        self.emit_bcond_label(0xA, frac_scan); // ge
        self.emit_add_regs(11, 10, 9);
        self.emit_ldrb_r(7, 11);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(9, 9, 1)?;
        self.emit_branch(int_loop);
        self.place_label(frac_scan);
        // r9 = last index to write (scan trailing zeros from LAST)
        self.emit_move(9, 12)?;
        let scan_loop = self.new_label();
        self.place_label(scan_loop);
        self.emit_cmp_reg(9, 8);
        self.emit_bcond_label(0xB, finish); // lt => no fraction digits
        self.emit_add_regs(11, 10, 9);
        self.emit_ldrb_r(7, 11);
        self.emit_cmp_imm(7, b'0' as u32);
        self.emit_bcond_label(1, frac_write); // ne => nonzero digit
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_branch(scan_loop);
        self.place_label(frac_write);
        self.emit_imm(7, b'.' as i64)?;
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_move(11, 8)?;
        let frac_out_loop = self.new_label();
        self.place_label(frac_out_loop);
        self.emit_add_regs(7, 10, 11);
        self.emit_ldrb_r(7, 7);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(11, 11, 1)?;
        self.emit_cmp_reg(11, 9);
        self.emit_bcond_label(0xD, frac_out_loop); // le
        self.emit_branch(finish);
        self.place_label(frac_out);
        self.emit_branch(finish);
        // E notation: d[.dddd]E<exp>, trailing zeros trimmed.
        self.place_label(e_notation);
        self.emit_adr(3, buf_offset + 52);
        self.emit_ldrb_r(12, 3);
        self.emit_sub_imm(12, 12, 1)?; // LAST
        self.emit_cmp_imm(4, 0);
        let no_sign3 = self.new_label();
        self.emit_bcond_label(0, no_sign3);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(no_sign3);
        self.emit_ldrb_r(3, 10);
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_move(9, 12)?; // LAST
                                // E format keeps all fraction digits (no trimming).
        self.emit_adr(11, buf_offset + 53);
        self.emit_ldrb_r(8, 11);
        self.emit_cmp_imm(8, 1);
        self.emit_bcond_label(0, e_frac_all); // eq => E format
        let e_scan = self.new_label();
        self.place_label(e_scan);
        self.emit_cmp_imm(9, 1);
        self.emit_bcond_label(0xB, e_exp_write); // lt => no fraction
        self.emit_add_regs(11, 10, 9);
        self.emit_ldrb_r(3, 11);
        self.emit_cmp_imm(3, b'0' as u32);
        let e_frac = self.new_label();
        self.emit_bcond_label(1, e_frac); // ne
        self.emit_sub_imm(9, 9, 1)?;
        self.emit_branch(e_scan);
        self.place_label(e_frac);
        self.emit_imm(3, b'.' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_imm(11, 1)?;
        let e_frac_loop = self.new_label();
        self.place_label(e_frac_loop);
        self.emit_add_regs(8, 10, 11);
        self.emit_ldrb_r(3, 8);
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(11, 11, 1)?;
        self.emit_cmp_reg(11, 9);
        self.emit_bcond_label(0xD, e_frac_loop); // le
        self.emit_branch(e_exp_write);
        self.place_label(e_frac_all);
        self.emit_imm(3, b'.' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_imm(11, 1)?;
        self.place_label(e_frac_all_loop);
        self.emit_add_regs(8, 10, 11);
        self.emit_ldrb_r(3, 8);
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(11, 11, 1)?;
        self.emit_cmp_reg(11, 9);
        self.emit_bcond_label(0xD, e_frac_all_loop); // le
        self.emit_branch(e_exp_write);
        self.place_label(e_frac_write);
        self.place_label(e_exp_write);
        self.emit_imm(3, b'E' as i64)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_cmp_imm(7, 0);
        let exp_pos = self.new_label();
        self.emit_bcond_label(0xA, exp_pos); // ge
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        match self.mode {
            ArmMode::Arm64 => self.emit_word(0xCB00_03E0 | (7 << 16) | 7, "neg x7, x7".to_string()),
            ArmMode::Arm32 => self.emit_word(
                0xE260_0000 | (7 << 16) | (7 << 12),
                "rsb r7, r7, #0".to_string(),
            ),
        }
        self.place_label(exp_pos);
        // Decimal exponent (r7 >= 0 now) via backward temp at buf+40.
        self.emit_adr(11, buf_offset + 40);
        self.emit_imm(12, 10)?;
        self.emit_move(9, 7)?;
        let exp_loop = self.new_label();
        self.place_label(exp_loop);
        self.emit_udiv(10, 9, 12);
        self.emit_msub(3, 10, 12, 9);
        self.emit_add_imm(3, 3, b'0' as u32)?;
        self.emit_strb_r(3, 11);
        self.emit_sub_imm(11, 11, 1)?;
        self.emit_move(9, 10)?;
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(1, exp_loop); // ne
        self.place_label(exp_first_done);
        // Cursor r11 now sits just before the first exponent digit;
        // copy forward until buf+40.
        self.emit_adr(12, buf_offset + 40);
        let exp_copy = self.new_label();
        self.place_label(exp_copy);
        self.emit_cmp_reg(11, 12);
        self.emit_bcond_label(0xA, finish); // ge
        self.emit_add_imm(11, 11, 1)?;
        self.emit_ldrb_r(7, 11);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_branch(exp_copy);
        self.place_label(finish);
        // ptr = base (r1), len = cursor - base (r2)
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xCB00_0000 | (6 << 16) | (5 << 5) | 2,
                "sub x2, x5, x6".to_string(),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE040_0000 | (5 << 16) | (2 << 12) | 6,
                "sub r2, r5, r6".to_string(),
            ),
        }
        self.emit_move(1, 6)?;
        self.emit_branch(int_done);
        // ---- F format (fmt==2): |x| scaled by 10^prec must fit
        //                                   // in a u64 (< 1e18), digits extracted backward
        //                                   // at buf+440, point inserted prec digits
        //                                   // from the right. ----
        self.place_label(f_path);
        self.emit_adr(6, buf_offset);
        self.emit_move(5, 6)?;
        // Sign from the bit pattern (preserves -0.0).
        self.emit_fmov_fp_gp(3, 2, 0)?;
        let f_sign_set = self.new_label();
        let f_sign_done = self.new_label();
        self.emit_imm(4, 0)?;
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_lsr_imm(3, 3, 63);
                self.emit_cmp_imm(3, 0);
                self.emit_bcond_label(1, f_sign_set); // ne
            }
            ArmMode::Arm32 => {
                self.emit_cmp_imm(2, 0);
                self.emit_bcond_label(0xB, f_sign_set); // lt
            }
        }
        self.emit_branch(f_sign_done);
        self.place_label(f_sign_set);
        self.emit_imm(4, 1)?;
        self.place_label(f_sign_done);
        self.emit_fp_unary(1, 1, 0)?; // d1 = |d0|
        self.emit_fp_copy(4, 1)?;
        self.emit_adr(3, buf_offset + 54);
        self.emit_ldrb_r(8, 3); // r8 = prec
        self.emit_fp_load_const(2, 10.0)?;
        self.emit_move(12, 8)?;
        let f_scale_loop = self.new_label();
        let f_scale_done = self.new_label();
        self.place_label(f_scale_loop);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0xD, f_scale_done); // le
        self.emit_fp_binop(BinOp::Mul, 1, 1, 2)?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(f_scale_loop);
        self.place_label(f_scale_done);
        // |x|*10^prec >= 1e18 => FP digit-loop fallback (f_big).
        let f_big = self.new_label();
        let sc = self.fp_scratch_for(&[1, 2])?;
        self.emit_fp_load_const(sc, 1e18)?;
        self.emit_fp_cmp(1, sc);
        self.emit_fp_bcond(BinOp::Ge, f_big, true)?;
        let sc = self.fp_scratch_for(&[1, 2])?;
        self.emit_fp_load_const(sc, 0.5)?;
        self.emit_fp_binop(BinOp::Add, 1, 1, sc)?;
        self.emit_conv_fp_to_int(9, 10, 1)?;
        // Extract scaled digits backward at buf+440; count -> r12.
        self.emit_adr(11, buf_offset + 440);
        let f_extract_loop = self.new_label();
        let f_extract_done = self.new_label();
        match self.mode {
            ArmMode::Arm64 => {
                self.emit_imm(12, 0)?;
                self.place_label(f_extract_loop);
                self.emit_cmp_imm(9, 0);
                self.emit_bcond_label(0, f_extract_done); // eq
                self.emit_imm(3, 10)?;
                self.emit_udiv(10, 9, 3);
                self.emit_msub(7, 10, 3, 9);
                self.emit_add_imm(7, 7, b'0' as u32)?;
                self.emit_strb_r(7, 11);
                self.emit_sub_imm(11, 11, 1)?;
                self.emit_move(9, 10)?;
                self.emit_add_imm(12, 12, 1)?;
                self.emit_branch(f_extract_loop);
                self.place_label(f_extract_done);
            }
            ArmMode::Arm32 => {
                self.emit_imm(8, 0)?;
                self.emit_imm(12, 10)?;
                let f_extract_body = self.new_label();
                self.place_label(f_extract_loop);
                self.emit_cmp_imm(9, 0);
                self.emit_bcond_label(1, f_extract_body); // ne
                self.emit_cmp_imm(10, 0);
                self.emit_bcond_label(1, f_extract_body); // ne
                self.emit_branch(f_extract_done);
                self.place_label(f_extract_body);
                self.emit_udiv(0, 10, 12);
                self.emit_msub(3, 0, 12, 10);
                self.emit_lsr_imm(1, 9, 16);
                self.emit_lsl_imm(3, 3, 16);
                self.emit_gp_orr_reg(3, 3, 1);
                self.emit_udiv(1, 3, 12);
                self.emit_msub(3, 1, 12, 3);
                self.emit_lsl_imm(2, 9, 16);
                self.emit_lsr_imm(2, 2, 16);
                self.emit_lsl_imm(3, 3, 16);
                self.emit_gp_orr_reg(2, 2, 3);
                self.emit_udiv(3, 2, 12);
                self.emit_lsl_imm(1, 1, 16);
                self.emit_gp_orr_reg(1, 1, 3);
                self.emit_msub(2, 3, 12, 2);
                self.emit_add_imm(2, 2, b'0' as u32)?;
                self.emit_strb_r(2, 11);
                self.emit_sub_imm(11, 11, 1)?;
                self.emit_move(9, 1)?;
                self.emit_move(10, 0)?;
                self.emit_add_imm(8, 8, 1)?;
                self.emit_branch(f_extract_loop);
                self.place_label(f_extract_done);
                self.emit_move(12, 8)?;
            }
        }
        let f_finish = self.new_label();
        let f_zero_out = self.new_label();
        let f_have_digits = self.new_label();
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0, f_zero_out); // eq => scaled == 0
        self.place_label(f_have_digits);
        // prec back into r8 (Arm32 extraction used r8 as count).
        self.emit_adr(3, buf_offset + 54);
        self.emit_ldrb_r(8, 3);
        // digit base r10 = r11 + 1
        self.emit_move(10, 11)?;
        self.emit_add_imm(10, 10, 1)?;
        // sign
        let f_no_sign = self.new_label();
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, f_no_sign);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(f_no_sign);
        // int_len = count - prec in r9
        self.emit_move(9, 12)?;
        self.emit_sub_regs(9, 9, 8);
        let f_int_copy = self.new_label();
        let f_point = self.new_label();
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0xC, f_int_copy); // gt
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_branch(f_point);
        self.place_label(f_int_copy);
        self.emit_imm(3, 0)?;
        let f_int_loop = self.new_label();
        self.place_label(f_int_loop);
        self.emit_cmp_reg(3, 9);
        self.emit_bcond_label(0xA, f_point); // ge
        self.emit_add_regs(11, 10, 3);
        self.emit_ldrb_r(7, 11);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(3, 3, 1)?;
        self.emit_branch(f_int_loop);
        self.place_label(f_point);
        self.emit_imm(9, b'.' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        // zeros_needed r7 = max(prec-count, 0); start_idx r9 = max(count-prec, 0)
        let f_zeros_ok = self.new_label();
        let f_start_ok = self.new_label();
        self.emit_move(7, 8)?;
        self.emit_sub_regs(7, 7, 12);
        self.emit_cmp_imm(7, 0);
        self.emit_bcond_label(0xA, f_zeros_ok); // ge
        self.emit_imm(7, 0)?;
        self.place_label(f_zeros_ok);
        self.emit_move(9, 12)?;
        self.emit_sub_regs(9, 9, 8);
        self.emit_cmp_imm(9, 0);
        self.emit_bcond_label(0xA, f_start_ok); // ge
        self.emit_imm(9, 0)?;
        self.place_label(f_start_ok);
        let f_zero_loop = self.new_label();
        let f_zero_done = self.new_label();
        self.place_label(f_zero_loop);
        self.emit_cmp_imm(7, 0);
        self.emit_bcond_label(0xD, f_zero_done); // le
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(7, 7, 1)?;
        self.emit_branch(f_zero_loop);
        self.place_label(f_zero_done);
        let f_copy_loop = self.new_label();
        self.place_label(f_copy_loop);
        self.emit_cmp_reg(9, 12);
        self.emit_bcond_label(0xA, f_finish); // ge
        self.emit_add_regs(11, 10, 9);
        self.emit_ldrb_r(7, 11);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(9, 9, 1)?;
        self.emit_branch(f_copy_loop);
        self.emit_branch(f_finish);
        self.place_label(f_zero_out);
        let f_zs_done = self.new_label();
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, f_zs_done);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(f_zs_done);
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_imm(9, b'.' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_adr(3, buf_offset + 54);
        self.emit_ldrb_r(12, 3);
        let f_zero2_loop = self.new_label();
        self.place_label(f_zero2_loop);
        self.emit_cmp_imm(12, 0);
        self.emit_bcond_label(0xD, f_finish); // le
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(12, 12, 1)?;
        self.emit_branch(f_zero2_loop);
        self.place_label(f_finish);
        match self.mode {
            ArmMode::Arm64 => self.emit_word(
                0xCB00_0000 | (6 << 16) | (5 << 5) | 2,
                "sub x2, x5, x6".to_string(),
            ),
            ArmMode::Arm32 => self.emit_word(
                0xE040_0000 | (5 << 16) | (2 << 12) | 6,
                "sub r2, r5, r6".to_string(),
            ),
        }
        self.emit_move(1, 6)?;
        self.emit_branch(int_done);
        // ---- F fallback for |x|*10^prec >= 1e18: integer digits
        // by repeated FP truncating division by 10, fraction
        // digits from the remainder. Trailing integer digits may
        // drift for |x| > 2^53 (f64 spacing), where the scaled
        // path above is not applicable anyway. ----
        self.place_label(f_big);
        self.emit_fp_copy(6, 4)?;
        self.emit_fp_floor(6)?;
        self.emit_fp_binop(BinOp::Sub, 7, 4, 6)?; // d7 = fraction remainder
        let f_big_no_sign = self.new_label();
        self.emit_cmp_imm(4, 0);
        self.emit_bcond_label(0, f_big_no_sign);
        self.emit_imm(9, b'-' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.place_label(f_big_no_sign);
        // Digit cursor in r7: r11 is clobbered by emit_fp_floor's
        // back-conversion on Arm32 (r10/r11 are its work pair).
        self.emit_adr(7, buf_offset + 440);
        self.emit_imm(8, 0)?;
        let f_big_loop = self.new_label();
        let f_big_int_done = self.new_label();
        self.place_label(f_big_loop);
        let sc = self.fp_scratch_for(&[4, 5, 6, 7, 2])?;
        self.emit_fp_load_const(sc, 1.0)?;
        self.emit_fp_cmp(4, sc);
        self.emit_fp_bcond(BinOp::Lt, f_big_int_done, true)?;
        self.emit_fp_binop(BinOp::Div, 5, 4, 2)?; // q = v/10 (d2 = 10.0)
        self.emit_fp_copy(6, 5)?;
        self.emit_fp_floor(6)?;
        self.emit_fp_binop(BinOp::Mul, 5, 6, 2)?;
        self.emit_fp_binop(BinOp::Sub, 5, 4, 5)?; // digit = v - trunc(q)*10
        self.emit_conv_fp_to_int(3, 2, 5)?;
        self.emit_add_imm(3, 3, b'0' as u32)?;
        self.emit_strb_r(3, 7);
        self.emit_sub_imm(7, 7, 1)?;
        self.emit_add_imm(8, 8, 1)?;
        self.emit_fp_copy(4, 6)?;
        self.emit_branch(f_big_loop);
        self.place_label(f_big_int_done);
        let f_big_point = self.new_label();
        let f_big_copy_int = self.new_label();
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(1, f_big_copy_int); // ne
        self.emit_imm(9, b'0' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_branch(f_big_point);
        self.place_label(f_big_copy_int);
        self.emit_move(10, 7)?;
        self.emit_add_imm(10, 10, 1)?;
        self.emit_adr(12, buf_offset + 440);
        let f_big_copy_loop = self.new_label();
        self.place_label(f_big_copy_loop);
        self.emit_cmp_reg(10, 12);
        self.emit_bcond_label(0xC, f_big_point); // gt => done
        self.emit_ldrb_r(7, 10);
        self.emit_strb_r(7, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_add_imm(10, 10, 1)?;
        self.emit_branch(f_big_copy_loop);
        self.place_label(f_big_point);
        self.emit_imm(9, b'.' as i64)?;
        self.emit_strb_r(9, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_adr(3, buf_offset + 54);
        self.emit_ldrb_r(8, 3); // prec
        let f_big_frac_loop = self.new_label();
        self.place_label(f_big_frac_loop);
        self.emit_cmp_imm(8, 0);
        self.emit_bcond_label(0xD, f_finish); // le
        self.emit_fp_binop(BinOp::Mul, 7, 7, 2)?;
        self.emit_fp_copy(5, 7)?;
        self.emit_fp_floor(5)?;
        self.emit_conv_fp_to_int(3, 2, 5)?;
        self.emit_fp_binop(BinOp::Sub, 7, 7, 5)?;
        self.emit_add_imm(3, 3, b'0' as u32)?;
        self.emit_strb_r(3, 5);
        self.emit_add_imm(5, 5, 1)?;
        self.emit_sub_imm(8, 8, 1)?;
        self.emit_branch(f_big_frac_loop);
        self.emit_branch(f_finish);
        self.place_label(int_done);
        let _ = frac_out;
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
        let cell = if key.ends_with('%') {
            if self.mode == ArmMode::Arm64 {
                8
            } else {
                4
            }
        } else {
            8
        };
        let pad = (cell - (self.data.len() % cell)) % cell;
        self.data.extend_from_slice(&vec![0; pad]);
        let offset = self.data.len();
        self.data.extend_from_slice(&vec![0; cell]);
        if key == "@%" {
            native_write_data_slot(&mut self.data, offset, 0x90A, cell);
        }
        self.global_num_slots.insert(key, offset);
        Ok(offset)
    }

    /// The @% system-variable cell (created with the hosted
    /// default 0x90A on first use, e.g. by the float formatter).
    fn ensure_at_pct_slot(&mut self) -> Result<usize> {
        self.ensure_global_num_slot("@%")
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
        self.data_addr_fixups.push((slot, offset, false));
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
                let fn_params = self.fn_params.get(&key).cloned().unwrap_or_default();
                let allocated_inputs = self.emit_call_args_mode(args, &fn_params)?;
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
                if self.is_float_expr(&args[0]) {
                    self.emit_expr_fp(&args[0], 0)?;
                    self.emit_float_to_string(true)?;
                } else {
                    self.emit_expr(&args[0], 0)?;
                    self.emit_int_to_string()?;
                } // ptr in 1, len in 2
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
        if self.is_float_expr(left) || self.is_float_expr(right) {
            let tmp = self.fp_temp_alloc()?;
            let result = self.emit_expr_fp(right, tmp).and_then(|()| {
                self.emit_expr_fp(left, 0)?;
                self.emit_fp_cmp(0, tmp);
                self.emit_fp_bcond(op, label, branch_if_true)?;
                Ok(())
            });
            self.fp_temp_free();
            return result;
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
        if self.is_float_expr(expr) {
            self.emit_expr_fp(expr, 0)?;
            let zero = self.fp_scratches_except(0)?.0;
            self.emit_fp_load_const(zero, 0.0)?;
            self.emit_fp_cmp(0, zero);
            self.emit_fp_bcond(
                if branch_if_true { BinOp::Ne } else { BinOp::Eq },
                label,
                true,
            )?;
            return Ok(());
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
        if self.current_fn_float && self.mode == ArmMode::Arm32 {
            self.emit_imm(1, 0)?; // hi word of the f64 zero result pair
        }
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
        if self.mode == ArmMode::Arm32 && !name.ends_with('%') && !name.ends_with('$') {
            // Plain (float) cell: store the sign-extended pair.
            self.emit_word(
                0xE1A0_0000 | (31 << 7) | (2 << 5) | (11 << 12) | reg,
                format!("asr r11, r{}, #31", reg),
            );
            return self.emit_store_var_bits(reg, 11, name);
        }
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

    /// Absolute output column/row cells for TAB, updated by
    /// emit_write's scan loop (the modulo-8 column byte at data
    /// offset 0 is kept separately for comma zones).
    fn ensure_output_tracking(&mut self) -> (usize, usize) {
        if let Some(pair) = self.output_tracking {
            return pair;
        }
        let slot_size = if self.mode == ArmMode::Arm64 { 8 } else { 4 };
        let pad = (slot_size - (self.data.len() % slot_size)) % slot_size;
        self.data.extend_from_slice(&vec![0; pad]);
        let col_offset = self.data.len();
        self.data.extend_from_slice(&vec![0; slot_size * 2]);
        self.output_tracking = Some((col_offset, col_offset + slot_size));
        (col_offset, col_offset + slot_size)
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
        match code {
            Some(expr) => self.emit_expr(expr, 0)?,
            None => self.emit_imm(0, 0)?,
        }
        self.emit_store_private_num(0, err_off)?;
        self.emit_imm(0, self.current_line as i64)?;
        self.emit_store_private_num(0, erl_off)?;
        self.emit_string_value_to(message, 1, 2)?;
        self.emit_store_private_pair(1, 2, report_off)?;
        self.emit_error_tail()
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
        // addr = table + pos * stride_bytes (stride is 32 bytes on
        // both modes: 4 slots on Arm64, 8 slots on Arm32)
        self.emit_move(addr_reg, pos_reg)?;
        for _ in 0..5 {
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
            // Field layout: Arm64 [line, floatbits, stroff, strlen];
            // Arm32 [line, floatlo, floathi, pad, stroff, strlen, ..]
            let (float_lo_field, float_hi_field, str_field) = match self.mode {
                ArmMode::Arm64 => (1, 1, 2),
                ArmMode::Arm32 => (1, 2, 4),
            };
            if is_str {
                self.emit_load_data_field(1, 5, str_field)?;
                self.emit_add_regs(1, 1, 10);
                self.emit_load_data_field(2, 5, str_field + 1)?;
                self.emit_store_string_var(name, 1, 2)?;
            } else if name.ends_with('%') {
                // % coercion: floor(x + 0.5), wrapped to i32.
                self.emit_load_data_field(0, 5, float_lo_field)?;
                if self.mode == ArmMode::Arm32 {
                    self.emit_load_data_field(1, 5, float_hi_field)?;
                }
                self.emit_fmov_gp_fp(0, 0, 1)?;
                let half = self.fp_scratches_except(0)?.0;
                self.emit_fp_load_const(half, 0.5)?;
                self.emit_fp_binop(BinOp::Add, 0, 0, half)?;
                self.emit_fp_floor(0)?;
                self.emit_conv_fp_to_int(0, 11, 0)?;
                self.emit_wrap_i32(0);
                self.emit_store_var_num(0, name)?;
            } else {
                self.emit_load_data_field(0, 5, float_lo_field)?;
                if self.mode == ArmMode::Arm32 {
                    self.emit_load_data_field(1, 5, float_hi_field)?;
                }
                self.emit_fmov_gp_fp(0, 0, 1)?;
                self.emit_fmov_fp_gp(0, 1, 0)?;
                self.emit_store_var_bits(0, 1, name)?;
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
            } else if name.ends_with('%') {
                self.emit_val_regs(0)?;
                self.emit_wrap_i32(0);
                self.emit_store_var_num(0, name)?;
            } else {
                self.emit_val_fp_regs(0)?;
                self.emit_fmov_fp_gp(0, 1, 0)?;
                self.emit_store_var_bits(0, 1, name)?;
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

fn native_data_parse_leading_float(text: &str) -> f64 {
    // Compile-time numeric representation of a string datum read
    // into a numeric variable: longest valid float prefix after
    // optional leading spaces/sign; no digits yields 0.
    let t = text.trim_start_matches([' ', '\t']);
    let bytes = t.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut any_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        any_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            any_digit = true;
            i += 1;
        }
    }
    if !any_digit {
        return 0.0;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    t[..i].parse::<f64>().unwrap_or(0.0)
}

fn native_write_data_slot(data: &mut [u8], at: usize, value: u64, slot_size: usize) {
    let bytes = value.to_le_bytes();
    data[at..at + slot_size].copy_from_slice(&bytes[..slot_size]);
}

fn build_native_data_table(c: &mut Compiler, program: &Program) -> Result<()> {
    let slot_size = if c.mode == ArmMode::Arm64 { 8 } else { 4 };
    let arm32 = c.mode == ArmMode::Arm32;
    // Each entry carries the datum as f64 bits plus its text form.
    // Layout (32-byte stride): Arm64 [line, floatbits, stroff,
    // strlen]; Arm32 [line, floatlo, floathi, pad, stroff, strlen, ..]
    let mut entries: Vec<(u32, u64, String)> = Vec::new();
    for line in &program.lines {
        for stmt in line.statements.iter() {
            if let Stmt::Data(values) = stmt {
                for value in values {
                    let (bits, text) = match value {
                        Expr::Number(n) => (n.to_bits(), crate::value::format_number(*n)),
                        Expr::Str(s) => (native_data_parse_leading_float(s).to_bits(), s.clone()),
                        _ => (0.0f64.to_bits(), String::new()),
                    };
                    entries.push((line.number, bits, text));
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
    let stride = 32usize;
    let str_field = if arm32 { 4 } else { 2 };
    let pad = (slot_size - (c.data.len() % slot_size)) % slot_size;
    c.data.extend_from_slice(&vec![0; pad]);
    let table_offset = c.data.len();
    c.data_table_offset = Some(table_offset);
    c.data.extend_from_slice(&vec![0; entries.len() * stride]);
    for (index, (line_number, bits, text)) in entries.iter().enumerate() {
        let entry_at = table_offset + index * stride;
        let str_offset = c.data.len();
        c.data.extend_from_slice(text.as_bytes());
        let rel_offset = (str_offset - table_offset) as u64;
        native_write_data_slot(&mut c.data, entry_at, *line_number as u64, slot_size);
        if arm32 {
            native_write_data_slot(&mut c.data, entry_at + slot_size, *bits, slot_size);
            native_write_data_slot(
                &mut c.data,
                entry_at + slot_size * 2,
                *bits >> 32,
                slot_size,
            );
        } else {
            native_write_data_slot(&mut c.data, entry_at + slot_size, *bits, slot_size);
        }
        native_write_data_slot(
            &mut c.data,
            entry_at + slot_size * str_field,
            rel_offset,
            slot_size,
        );
        native_write_data_slot(
            &mut c.data,
            entry_at + slot_size * (str_field + 1),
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
                mode == ArmMode::Arm32,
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
        output_tracking: None,
        channel_table_offset: None,
        channel_next_offset: 0,
        error_state_offset: None,
        error_handler: None,
        error_handler_prev: None,
        asm_cave_offset: None,
        data_addr_fixups: Vec::new(),
        fp_consts: HashMap::new(),
        fp_temp_cursor: 0,
        float_fns: std::collections::HashSet::new(),
        fn_params: HashMap::new(),
        proc_params: HashMap::new(),
        current_fn_float: false,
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
        // Enable FP/SIMD at EL1 (CPACR FPEN / CP10+CP11 full access);
        // Linux ELFs inherit this from the kernel at EL0.
        match mode {
            ArmMode::Arm64 => {
                c.emit_word(0xD538_1041, "mrs x1, cpacr_el1");
                c.emit_imm(0, 0x30_0000)?;
                c.emit_word(0xAA00_0021, "orr x1, x1, x0");
                c.emit_word(0xD518_1041, "msr cpacr_el1, x1");
                c.emit_word(0xD503_3FDF, "isb");
            }
            ArmMode::Arm32 => {
                c.emit_imm(0, 0xF0_0000)?;
                c.emit_word(0xEE01_0F50, "mcr p15, 0, r0, c1, c0, 2");
                c.emit_word(0xF57F_F06F, "isb");
                // FPEXC.EN too (QEMU's A15 model requires it).
                c.emit_imm(0, 0x4000_0000)?;
                c.emit_word(0xEEE8_0A10, "vmsr fpexc, r0");
                c.emit_word(0xF57F_F06F, "isb");
            }
        }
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
                            mode == ArmMode::Arm32,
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
            // Plain (float) globals are 8-byte cells on both modes;
            // % globals keep the mode slot size.
            let cell = if key.ends_with('%') { slot_size } else { 8 };
            let pad = (cell - (c.data.len() % cell)) % cell;
            c.data.extend_from_slice(&vec![0; pad]);
            let offset = c.data.len();
            c.data.extend_from_slice(&vec![0; cell]);
            if key == "@%" {
                native_write_data_slot(&mut c.data, offset, 0x90A, cell);
            }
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
                    c.fn_params
                        .insert(name.to_ascii_uppercase(), params.clone());
                    if !name.ends_with('%') && !name.ends_with('$') {
                        c.float_fns.insert(name.to_ascii_uppercase());
                    }
                } else {
                    c.procedures.insert(name.to_ascii_uppercase(), label);
                    c.proc_params
                        .insert(name.to_ascii_uppercase(), params.clone());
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
    for (is_fn, name, label, start, end, params, ret_params) in definitions {
        compile_native_function(
            &mut c,
            program,
            label,
            start,
            end,
            &params,
            &ret_params,
            &name,
            is_fn,
        )?;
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
            if name.ends_with('%') {
                if c.is_float_expr(value) {
                    // BBC % coercion: floor(x + 0.5), wrapped to i32.
                    c.emit_expr_fp(value, 0)?;
                    let half = c.fp_scratches_except(0)?.0;
                    c.emit_fp_load_const(half, 0.5)?;
                    c.emit_fp_binop(BinOp::Add, 0, 0, half)?;
                    c.emit_fp_floor(0)?;
                    c.emit_conv_fp_to_int(0, 1, 0)?;
                } else {
                    c.emit_expr(value, 0)?;
                }
                c.emit_wrap_i32(0);
                c.emit_store_var_num(0, name)?;
            } else {
                c.emit_expr_fp(value, 0)?;
                c.emit_fmov_fp_gp(0, 1, 0)?;
                c.emit_store_var_bits(0, 1, name)?;
            }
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
                c.data_addr_fixups
                    .push((slot, storage_offset, !name.ends_with('%')));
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
    arm32: bool,
) -> Result<()> {
    // Plain (float) numeric variables occupy two 4-byte slots on
    // Arm32 (one 8-byte slot on Arm64); % variables one slot.
    let width = |key: &str| -> usize {
        if arm32 && !key.ends_with('%') && !key.ends_with('$') {
            2
        } else {
            1
        }
    };
    match stmt {
        Stmt::Assign {
            name,
            indices,
            value,
        } if indices.is_empty() && !name.ends_with('$') => {
            let key = name.to_ascii_uppercase();
            if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key.clone()) {
                e.insert(*next_slot);
                *next_slot += width(&key);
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
            if let std::collections::hash_map::Entry::Vacant(e) = str_slots.entry(key.clone()) {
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
                collect_native_slots(
                    nested,
                    slots,
                    arrays,
                    next_slot,
                    last_numeric,
                    str_slots,
                    arm32,
                )?;
            }
        }
        Stmt::When { body, .. } | Stmt::Otherwise { body } => {
            for nested in body {
                collect_native_slots(
                    nested,
                    slots,
                    arrays,
                    next_slot,
                    last_numeric,
                    str_slots,
                    arm32,
                )?;
            }
        }
        Stmt::ElseWithIf(inner) => {
            collect_native_slots(
                inner,
                slots,
                arrays,
                next_slot,
                last_numeric,
                str_slots,
                arm32,
            )?;
        }
        Stmt::LineInput { targets, .. } => {
            for (name, _) in targets {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::For { var, .. } => {
            let key = var.to_ascii_uppercase();
            let next = *next_slot;
            slots.entry(key.clone()).or_insert(next);
            *next_slot += width(&key);
        }
        Stmt::Local(names) => {
            for name in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::InputHash { names, .. } => {
            for (name, _) in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::Read(names) => {
            for name in names {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::Swap(left, right) => {
            for name in [left, right] {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::Input(items) => {
            for (_, name, _) in items {
                let key = name.to_ascii_uppercase();
                if key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        str_slots.entry(key.clone())
                    {
                        let base = *next_slot;
                        e.insert(base);
                        *next_slot += 2;
                    }
                } else if let std::collections::hash_map::Entry::Vacant(e) =
                    slots.entry(key.clone())
                {
                    e.insert(*next_slot);
                    *next_slot += width(&key);
                }
            }
        }
        Stmt::DimBytes(defs) => {
            for (name, _) in defs {
                let key = name.to_ascii_uppercase();
                if !key.ends_with('$') {
                    if let std::collections::hash_map::Entry::Vacant(e) = slots.entry(key.clone()) {
                        e.insert(*next_slot);
                        *next_slot += width(&key);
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
                let is_float = !is_string && !key.ends_with('%');
                let elem_slots = if is_string || (is_float && arm32) {
                    2
                } else {
                    1
                };
                arrays.insert(
                    key,
                    ArraySlot {
                        base: *next_slot,
                        stride,
                        len: size * elem_slots,
                        data_offset: None,
                        is_float,
                    },
                );
                *next_slot += size * elem_slots;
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
    let proc_params = c.proc_params.get(&key).cloned().unwrap_or_default();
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
        let allocated_inputs = c.emit_call_args_mode(&call_args, &proc_params)?;
        let mut extra = 0u32;
        for (i, a) in call_args.iter().enumerate() {
            let plain = proc_params
                .get(i)
                .is_some_and(|p| !p.ends_with('$') && !p.ends_with('%'));
            extra += if c.is_string_expr(a) || (plain && c.mode == ArmMode::Arm32) {
                2
            } else {
                1
            };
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
        let allocated_inputs = c.emit_call_args_mode(args, &proc_params)?;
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
                    } else if c.current_fn_float {
                        c.emit_expr_fp(expr, 0)?;
                        c.emit_fmov_fp_gp(0, 1, 0)?;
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
    if !var.ends_with('%') {
        // Float loop variable: FP start/check/increment.
        c.emit_expr_fp(start, 0)?;
        c.emit_fmov_fp_gp(0, 1, 0)?;
        c.emit_store_var_bits(0, 1, var)?;
        let check = c.new_label();
        let done = c.new_label();
        c.place_label(check);
        let op = if step_value >= 0.0 {
            BinOp::Gt
        } else {
            BinOp::Lt
        };
        let var_expr = Expr::Var(var.to_string());
        c.emit_compare_branch(op, &var_expr, end, done, true)?;
        let mut inner = exits;
        inner.for_label = Some(done);
        compile_native_range_with_exits(c, program, line_index + 1, next_index, inner)?;
        c.emit_expr_fp(&var_expr, 0)?;
        let tmp = c.fp_scratches_except(0)?.0;
        c.emit_fp_load_const(tmp, step_value)?;
        c.emit_fp_binop(BinOp::Add, 0, 0, tmp)?;
        c.emit_fmov_fp_gp(0, 1, 0)?;
        c.emit_store_var_bits(0, 1, var)?;
        c.emit_branch(check);
        c.place_label(done);
        return Ok(done);
    }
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
                } else if c.current_fn_float {
                    c.emit_expr_fp(expr, 0)?;
                    c.emit_fmov_fp_gp(0, 1, 0)?;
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

#[allow(clippy::too_many_arguments)]
fn compile_native_function(
    c: &mut Compiler,
    program: &Program,
    label: usize,
    start: usize,
    end: usize,
    params: &[String],
    ret_params: &[String],
    name: &str,
    is_fn: bool,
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
    let saved_fn_float = c.current_fn_float;
    c.current_fn_float = is_fn && !name.ends_with('%') && !name.ends_with('$');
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
            let w = if c.mode == ArmMode::Arm32 && !key.ends_with('%') {
                2
            } else {
                1
            };
            slots.insert(key, next_slot);
            next_slot += w;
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
                c.mode == ArmMode::Arm32,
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
            if c.mode == ArmMode::Arm32 && !key.ends_with('%') {
                c.emit_store(reg + 1, slot + 1)?;
                reg += 2;
            } else {
                reg += 1;
            }
        }
    }
    // For RETURN params: caller passes addresses in regs after normal args.
    // Save those addresses into temp slots so we can write back on return.
    let mut ret_ptr_slots: Vec<(usize, usize, bool, bool)> = Vec::new(); // (param_slot, ptr_temp_slot, is_string, is_plain_float)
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
            let is_plain = !is_str && !key.ends_with('%');
            ret_ptr_slots.push((param_slot, ptr_slot, is_str, is_plain));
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
        let cell = if key.ends_with('$') {
            slot_size * 2
        } else if key.ends_with('%') {
            slot_size
        } else {
            8
        };
        let pad = (cell - (c.data.len() % cell)) % cell;
        c.data.extend_from_slice(&vec![0; pad]);
        let offset = c.data.len();
        if key.ends_with('$') {
            c.str_slots.remove(&key);
            if !c.private_str_slots.contains_key(&key) {
                c.data.extend_from_slice(&vec![0; cell]); // ptr + len
                c.private_str_slots.insert(key, offset);
            }
        } else {
            c.slots.remove(&key);
            if !c.private_slots.contains_key(&key) {
                c.data.extend_from_slice(&vec![0; cell]);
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
        } else if c.current_fn_float {
            c.emit_expr_fp(&expr, 0)?;
            c.emit_fmov_fp_gp(0, 1, 0)?;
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
    if c.current_fn_float && c.mode == ArmMode::Arm32 {
        c.emit_imm(1, 0)?; // hi word of the f64 zero result pair
    }
    c.place_label(return_label);
    // write back RETURN params
    for (param_slot, ptr_slot, is_str, is_plain) in ret_ptr_slots {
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
            if is_plain && c.mode == ArmMode::Arm32 {
                c.emit_load(0, param_slot + 1)?;
                c.emit_add_imm(1, 1, 4)?;
                c.emit_store_base(0, 1)?;
            }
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
    c.current_fn_float = saved_fn_float;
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
