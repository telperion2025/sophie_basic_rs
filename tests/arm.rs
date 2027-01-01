#![cfg(feature = "std")]
// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.

use sophie_basic::arm::{backend_policy, compile_numeric, ArmMode};
use sophie_basic::parser::parse_expression;

fn compile(expr: &str, mode: ArmMode) -> Vec<u8> {
    let expr = parse_expression(expr).unwrap();
    compile_numeric(&expr, mode).unwrap().bytes
}

#[test]
fn arm64_mov_and_ret_encoding() {
    // A numeric literal is a float in the native model:
    // adr/ldr d0, fcvtzs, asr (sign extend), ret.
    assert_eq!(
        compile("42", ArmMode::Arm64),
        [
            0x0C, 0x00, 0x00, 0x10, 0x80, 0x01, 0x40, 0xFD, 0x00, 0x00, 0x78, 0x9E, 0x0B, 0xFC,
            0x7F, 0x93, 0xC0, 0x03, 0x5F, 0xD6
        ]
    );
}

#[test]
fn arm32_movw_and_bx_encoding() {
    // Float literal: movw/movt r12 (unpatched placeholder), vldr d0,
    // ... conversion ..., bx lr.
    let bytes = compile("42", ArmMode::Arm32);
    assert_eq!(
        &bytes[0..12],
        &[0x00, 0xC0, 0x00, 0xE3, 0x00, 0xC0, 0x40, 0xE3, 0x00, 0x0B, 0x9C, 0xED]
    );
    assert_eq!(&bytes[bytes.len() - 4..], &[0x1E, 0xFF, 0x2F, 0xE1]);
}

#[test]
fn arm_codegen_compiles_arithmetic_expression() {
    let bytes = compile("2+3*4", ArmMode::Arm64);
    assert!(bytes.len() >= 20);
    let asm = compile_numeric(&parse_expression("2+3*4").unwrap(), ArmMode::Arm64)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm.contains("fMul d8, d8, d9"));
    assert!(asm.contains("fAdd d0, d0, d8"));
}

#[test]
fn policy_is_explicit() {
    assert!(backend_policy().contains("native compiler"));
}

#[test]
fn arm_compiles_numeric_assignments() {
    let source = "10 X=2+3*4\n20 Y=X+1\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.iter().any(|line| line.contains("str x0, [x12]")));
    assert!(code.asm.iter().any(|line| line.contains("ldr x0, [x12]")));
    assert!(code.asm.iter().any(|line| line.contains("fMul")));
    assert!(code.asm.iter().any(|line| line.contains("ret")));
}

#[test]
fn arm32_compiles_numeric_assignments() {
    let source = "10 X=2+3*4\n20 Y=X+1\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    assert!(code.asm.iter().any(|line| line.contains("str r0, [r12]")));
    assert!(code.asm.iter().any(|line| line.contains("ldr r0, [r12]")));
    assert!(code.asm.iter().any(|line| line.contains("bx lr")));
}

#[test]
fn arm64_compiles_inline_if() {
    let source = "10 X=1\n20 IF X=1 THEN Y=2 ELSE Y=3\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("fcmp d0, d8"));
    assert!(asm.contains("L"));
    assert!(asm.contains("ret"));
}

#[test]
fn arm32_compiles_inline_if() {
    let source = "10 X=1\n20 IF X=1 THEN Y=2 ELSE Y=3\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("vcmp.f64 d0, d8"));
    assert!(asm.contains("bx lr"));
}

#[test]
fn arm64_compiles_for_loop() {
    let source = "10 X=0\n20 FOR I=1 TO 3\n30 X=X+I\n40 NEXT I\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("fcmp d0, d8"));
    assert!(asm.contains("b."));
    assert!(asm.contains("ret"));
}

#[test]
fn arm64_compiles_block_if() {
    let source = "10 X=1\n20 IF X=1 THEN\n30 Y=2\n40 ELSE\n50 Y=3\n60 ENDIF\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("fcmp"));
    assert!(asm.contains("L"));
}

#[test]
fn arm64_compiles_while_and_repeat() {
    let source =
        "10 X=0\n20 WHILE X<2\n30 X=X+1\n40 ENDWHILE\n50 REPEAT\n60 X=X-1\n70 UNTIL X=0\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.iter().any(|line| line.contains("fcmp")));
    assert!(code.asm.iter().any(|line| line.contains("b.")));
}

#[test]
fn arm64_compiles_native_function_call() {
    let source = "10 X=FNADD(2,3)\n20 END\n100 DEF FNADD(A,B)\n110 =A+B\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("fAdd d0, d0, d8"));
    assert!(asm.matches("ret").count() >= 2);
}

#[test]
fn arm32_compiles_native_function_call() {
    let source = "10 X=FNADD(2,3)\n20 END\n100 DEF FNADD(A,B)\n110 =A+B\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("vAdd.f64 d0, d0, d8"));
}

#[test]
fn arm64_nested_native_calls_save_link_register() {
    let source = "10 X=FNADD(1,2)\n20 END\n100 DEF FNADD(A,B)\n110 =A+FNINC(B)\n200 DEF FNINC(N)\n210 =N+1\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("stp x29, x30, [sp, #-16]!"));
    assert!(asm.contains("ldp x29, x30, [sp], #16"));
    assert!(asm.matches("bl L").count() >= 2);
}

#[test]
fn arm32_nested_native_calls_save_link_register() {
    let source = "10 X=FNADD(1,2)\n20 END\n100 DEF FNADD(A,B)\n110 =A+FNINC(B)\n200 DEF FNINC(N)\n210 =N+1\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("push {r11, lr}"));
    assert!(asm.contains("pop {r11, pc}"));
    assert!(asm.matches("bl L").count() >= 2);
}

#[test]
fn arm64_compiles_native_procedure_call() {
    let source = "10 X=0\n20 PROCSET\n30 END\n100 DEF PROCSET\n110 X=2\n120 ENDPROC\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("stp x29, x30"));
}

#[test]
fn arm64_compiles_multiple_call_arguments() {
    let source = "10 X=FNADD(FNINC(1),FNINC(2))\n20 END\n100 DEF FNADD(A,B)\n110 =A+B\n200 DEF FNINC(N)\n210 =N+1\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(
        code.asm
            .iter()
            .filter(|line| line.starts_with("bl"))
            .count()
            >= 3
    );
}

#[test]
fn arm64_compiles_native_array() {
    let source = "10 DIM A(2)\n20 A(1)=42\n30 X=A(1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str x9, [x2]"));
    assert!(asm.contains("ldr x9, [x2]"));
}

#[test]
fn arm32_compiles_native_array() {
    let source = "10 DIM A(2)\n20 A(1)=42\n30 X=A(1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r9, [r2]"));
    assert!(asm.contains("ldr r9, [r2]"));
}

#[test]
fn arm64_compiles_2d_array() {
    let source = "10 DIM A(1,2)\n20 A(0,1)=42\n30 X=A(0,1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("mul"));
    assert!(asm.contains("str x9, [x2]"));
    assert!(asm.contains("ldr x9, [x2]"));
}

#[test]
fn arm32_compiles_2d_array() {
    let source = "10 DIM A(1,2)\n20 A(0,1)=42\n30 X=A(0,1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("mul"));
    assert!(asm.contains("str r9, [r2]"));
}

#[test]
fn arm64_compiles_native_string_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("adr x1"));
    assert!(asm.contains("svc #0"));
    assert!(contains_bytes(&code.bytes, b"HELLO"));
}

#[test]
fn arm32_compiles_native_string_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("movw r1"));
    assert!(asm.contains("movt r1"));
    assert!(asm.contains("svc #0"));
    assert!(contains_bytes(&code.bytes, b"HELLO"));
}

#[test]
fn arm64_elf_has_header_and_data() {
    let bytes =
        sophie_basic::arm::compile_program_elf("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm64)
            .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 2); // 64-bit
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 183); // AArch64
    assert!(contains_bytes(&bytes, b"HELLO"));
}

#[test]
fn arm32_elf_has_header_and_data() {
    let bytes =
        sophie_basic::arm::compile_program_elf("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm32)
            .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 1); // 32-bit
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 40); // ARM
    assert!(contains_bytes(&bytes, b"HELLO"));
}

#[test]
fn arm64_compiles_native_numeric_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT 42\n20 PRINT -7\n30 END\n", ArmMode::Arm64)
            .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("udiv x1, x0, x3"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_numeric_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT 42\n20 PRINT -7\n30 END\n", ArmMode::Arm32)
            .unwrap();
    let asm = code.asm.join("\n");
    // Float fast path uses the Arm32 i64 printer (pair division).
    assert!(asm.contains("udiv r9, r8, r12"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm64_compiles_native_string_variable_print() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"HELLO\"\n20 PRINT A$\n30 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str x1, [x12]"));
    assert!(asm.contains("ldr x1, [x12]"));
    assert!(asm.contains("svc #0"));
    assert!(contains_bytes(&code.bytes, b"HELLO"));
}

#[test]
fn arm32_compiles_native_string_variable_print() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"HELLO\"\n20 PRINT A$\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r1, [r12]"));
    assert!(asm.contains("ldr r1, [r12]"));
    assert!(asm.contains("svc #0"));
    assert!(contains_bytes(&code.bytes, b"HELLO"));
}

#[test]
fn arm64_compiles_proc_return_param() {
    let source = "10 DEF PROC ADD1(RETURN X)\n20 X=X+1\n30 ENDPROC\n40 A=41\n50 PROC ADD1(RETURN A)\n60 PRINT A\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str x0, [x1]")); // writeback
    assert!(asm.contains("bl L"));
}

#[test]
fn arm32_compiles_proc_return_param() {
    let source = "10 DEF PROC ADD1(RETURN X)\n20 X=X+1\n30 ENDPROC\n40 A=41\n50 PROC ADD1(RETURN A)\n60 PRINT A\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r0, [r1]"));
    assert!(asm.contains("bl L"));
}

#[test]
fn arm64_compiles_native_len() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"HELLO\"\n20 PRINT LEN(A$)\n30 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldr x0, [x3]")); // load len cell
    assert!(asm.contains("udiv x1, x0, x3")); // print int
}

#[test]
fn arm32_compiles_native_len() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"HELLO\"\n20 PRINT LEN(A$)\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldr r0, [r3]"));
    assert!(asm.contains("udiv r1, r0, r3"));
}

#[test]
fn arm64_compiles_native_string_compare() {
    let source = "10 A$=\"YES\"\n20 IF A$=\"YES\" THEN PRINT \"OK\"\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp w6, w7"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_string_compare() {
    let source = "10 A$=\"YES\"\n20 IF A$=\"YES\" THEN PRINT \"OK\"\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp r6, r7"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm64_compiles_native_chr_and_asc() {
    let code = sophie_basic::arm::compile_program(
        "10 PRINT CHR$(65)\n20 PRINT ASC(\"A\")\n30 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb w0, [x3]"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_chr_and_asc() {
    let code = sophie_basic::arm::compile_program(
        "10 PRINT CHR$(65)\n20 PRINT ASC(\"A\")\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb r0, [r3]"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm64_compiles_native_string_param_proc() {
    let source = "10 DEF PROC P(S$)\n20 PRINT S$\n30 ENDPROC\n40 PROC P(\"HI\")\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_string_param_proc() {
    let source = "10 DEF PROC P(S$)\n20 PRINT S$\n30 ENDPROC\n40 PROC P(\"HI\")\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm64_compiles_native_string_return_param() {
    let source = "10 DEF PROC SET(RETURN S$)\n20 S$=\"OK\"\n30 ENDPROC\n40 A$=\"\"\n50 PROC SET(RETURN A$)\n60 PRINT A$\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str x0, [x1]"));
    assert!(asm.contains("bl L"));
}

#[test]
fn arm32_compiles_native_string_return_param() {
    let source = "10 DEF PROC SET(RETURN S$)\n20 S$=\"OK\"\n30 ENDPROC\n40 A$=\"\"\n50 PROC SET(RETURN A$)\n60 PRINT A$\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r0, [r1]"));
    assert!(asm.contains("bl L"));
}

#[test]
fn arm64_compiles_native_str() {
    let source = "10 X=-42\n20 PRINT STR$(X)\n30 A$=STR$(X+1)\n40 PRINT A$\n50 IF STR$(X)=\"-42\" THEN PRINT \"MATCH\"\n60 IF STR$(X)=STR$(X) THEN PRINT \"SAME\"\n70 DEF PROC P(S$)\n80 PRINT S$\n90 ENDPROC\n100 PROC P(STR$(X))\n110 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("udiv x1, x0, x3"));
    assert!(asm.contains("msub x2, x1, x3, x0"));
    assert!(asm.contains("cmp x9, x2"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_str() {
    let source = "10 X=-42\n20 PRINT STR$(X)\n30 A$=STR$(X+1)\n40 PRINT A$\n50 IF STR$(X)=\"-42\" THEN PRINT \"MATCH\"\n60 IF STR$(X)=STR$(X) THEN PRINT \"SAME\"\n70 DEF PROC P(S$)\n80 PRINT S$\n90 ENDPROC\n100 PROC P(STR$(X))\n110 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("udiv r9, r8, r12"));
    assert!(asm.contains("mls r3, r9, r12, r8"));
    assert!(asm.contains("cmp r9, r2"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_reassignment_reuses_existing_cell() {
    let code =
        sophie_basic::arm::compile_program("10 X=1\n20 X=2\n30 PRINT X\n40 END\n", ArmMode::Arm32)
            .unwrap();
    let asm = code.asm.join("\n");
    assert_eq!(asm.matches("str r0, [r12]").count(), 2);
}

#[test]
fn arm32_compiles_native_val() {
    let source = "10 A$=\" -42 \"\n20 X=VAL(A$)\n30 PRINT X\n40 PRINT VAL(STR$(X))\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb r6, [r3]"));
    assert!(asm.contains("vMul.f64"));
    assert!(asm.contains("vneg.f64"));
}

#[test]
fn arm64_compiles_native_val() {
    let source = "10 A$=\" -42 \"\n20 X=VAL(A$)\n30 PRINT X\n40 PRINT VAL(STR$(X))\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb w6, [x3]"));
    assert!(asm.contains("fMul"));
    assert!(asm.contains("fneg"));
}

#[test]
fn arm32_compiles_native_string_slices() {
    let source = "10 A$=\"HELLO WORLD\"\n20 PRINT LEFT$(A$,5)\n30 PRINT RIGHT$(A$,5)\n40 PRINT MID$(A$,7,3)\n50 PRINT MID$(A$,7)\n60 B$=MID$(A$,7,3)\n70 PRINT B$\n80 PRINT LEN(LEFT$(A$,5))\n90 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp r3"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm64_compiles_native_string_slices() {
    let source = "10 A$=\"HELLO WORLD\"\n20 PRINT LEFT$(A$,5)\n30 PRINT RIGHT$(A$,5)\n40 PRINT MID$(A$,7,3)\n50 PRINT MID$(A$,7)\n60 B$=MID$(A$,7,3)\n70 PRINT B$\n80 PRINT LEN(LEFT$(A$,5))\n90 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp x3"));
    assert!(asm.contains("svc #0"));
}

#[test]
fn arm32_compiles_native_string_concat() {
    let source = "10 A$=\"HELLO\"\n20 B$=\" WORLD\"\n30 C$=A$+B$+\"!\"\n40 PRINT C$\n50 PRINT LEN(A$+B$)\n60 PRINT LEFT$(A$+B$,5)\n70 IF A$+B$=\"HELLO WORLD\" THEN PRINT \"OK\"\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("movw r7")); // syscall register setup
    assert!(asm.contains("strb r7, [r6]"));
    assert!(asm.contains("cmp r4, #0"));
}

#[test]
fn arm64_compiles_native_string_concat() {
    let source = "10 A$=\"HELLO\"\n20 B$=\" WORLD\"\n30 C$=A$+B$+\"!\"\n40 PRINT C$\n50 PRINT LEN(A$+B$)\n60 PRINT LEFT$(A$+B$,5)\n70 IF A$+B$=\"HELLO WORLD\" THEN PRINT \"OK\"\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("movz x8")); // syscall register setup
    assert!(asm.contains("strb w7, [x6]"));
    assert!(asm.contains("cmp x4, #0"));
}

#[test]
fn arm32_compiles_native_string_fn_return() {
    let source = "10 DEF FN GREET$(NAME$)\n20 =\"HELLO \"+NAME$+\"!\"\n30 ENDPROC\n40 X$=FN GREET$(\"WORLD\")\n50 PRINT X$\n60 PRINT FN GREET$(\"SOPHIE\")\n70 IF FN GREET$(\"X\")=\"HELLO X!\" THEN PRINT \"MATCH\"\n80 PRINT LEN(FN GREET$(\"AB\"))\n90 PRINT LEFT$(FN GREET$(\"ABC\"),6)\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("strb r7")); // concat copy machinery
    assert!(asm.contains("cmp r4, #0"));
}

#[test]
fn arm64_compiles_native_string_fn_return() {
    let source = "10 DEF FN GREET$(NAME$)\n20 =\"HELLO \"+NAME$+\"!\"\n30 ENDPROC\n40 X$=FN GREET$(\"WORLD\")\n50 PRINT X$\n60 PRINT FN GREET$(\"SOPHIE\")\n70 IF FN GREET$(\"X\")=\"HELLO X!\" THEN PRINT \"MATCH\"\n80 PRINT LEN(FN GREET$(\"AB\"))\n90 PRINT LEFT$(FN GREET$(\"ABC\"),6)\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("strb w7")); // concat copy machinery
    assert!(asm.contains("cmp x4, #0"));
}

#[test]
fn arm32_compiles_inline_string_fn_return() {
    let code = sophie_basic::arm::compile_program(
        "10 DEF FNGREET$(X$)=\"HELLO \"+X$\n20 PRINT FNGREET$(\"W\")\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("bl L"));
}

#[test]
fn arm64_compiles_inline_string_fn_return() {
    let code = sophie_basic::arm::compile_program(
        "10 DEF FNGREET$(X$)=\"HELLO \"+X$\n20 PRINT FNGREET$(\"W\")\n30 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("bl L"));
}

#[test]
fn arm32_compiles_inline_numeric_fn() {
    let code = sophie_basic::arm::compile_program(
        "10 DEF FNDOUBLE(X)=X*2\n20 PRINT FNDOUBLE(21)\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("bl L"));
}

#[test]
fn arm64_compiles_inline_numeric_fn() {
    let code = sophie_basic::arm::compile_program(
        "10 DEF FNDOUBLE(X)=X*2\n20 PRINT FNDOUBLE(21)\n30 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("bl L"));
}

#[test]
fn arm32_compiles_chr_asc_on_string_expressions() {
    let source = "10 A$=\"HELLO\"\n20 B$=CHR$(67)+A$\n30 PRINT B$\n40 PRINT CHR$(65)+\"B\"\n50 PRINT ASC(CHR$(66))\n60 PRINT ASC(LEFT$(A$,1))\n70 PRINT ASC(RIGHT$(A$,1))\n80 PRINT ASC(RIGHT$(A$,0))\n90 PRINT ASC(STR$(65))\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb r0, [r3]"));
    assert!(asm.contains("ldrb r0, [r1]"));
}

#[test]
fn arm64_compiles_chr_asc_on_string_expressions() {
    let source = "10 A$=\"HELLO\"\n20 B$=CHR$(67)+A$\n30 PRINT B$\n40 PRINT CHR$(65)+\"B\"\n50 PRINT ASC(CHR$(66))\n60 PRINT ASC(LEFT$(A$,1))\n70 PRINT ASC(RIGHT$(A$,1))\n80 PRINT ASC(RIGHT$(A$,0))\n90 PRINT ASC(STR$(65))\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb w0, [x3]"));
    assert!(asm.contains("ldrb w0, [x1]"));
}

#[test]
fn arm32_compiles_native_instr() {
    let source = "10 A$=\"HELLO WORLD\"\n20 PRINT INSTR(A$,\"WORLD\")\n30 PRINT INSTR(A$,\"L\",4)\n40 PRINT INSTR(A$,\"X\")\n50 PRINT INSTR(A$,\"\")\n60 PRINT INSTR(CHR$(65)+CHR$(66),\"AB\")\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb r11, [r10]"));
    assert!(asm.contains("ldrb r2, [r10]"));
    assert!(asm.contains("cmp r7"));
}

#[test]
fn arm64_compiles_native_instr() {
    let source = "10 A$=\"HELLO WORLD\"\n20 PRINT INSTR(A$,\"WORLD\")\n30 PRINT INSTR(A$,\"L\",4)\n40 PRINT INSTR(A$,\"X\")\n50 PRINT INSTR(A$,\"\")\n60 PRINT INSTR(CHR$(65)+CHR$(66),\"AB\")\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb w11, [x10]"));
    assert!(asm.contains("ldrb w2, [x10]"));
    assert!(asm.contains("cmp x7"));
}

#[test]
fn arm32_compiles_native_string_repeat() {
    let source = "10 PRINT STRING$(3,\"A\")\n20 PRINT STRING$(4,66)\n30 PRINT STRING$(4,CHR$(67))\n40 PRINT STRING$(5,LEFT$(\"HELLO\",1))\n50 PRINT STRING$(0,\"X\")\n60 PRINT STRING$(-1,\"X\")\n70 A$=STRING$(4,\"Z\")+\"!\"\n80 PRINT A$\n90 PRINT LEN(STRING$(5,\"Q\"))\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb r3, [r5]"));
    assert!(asm.contains("ldrb r3, [r1]"));
}

#[test]
fn arm64_compiles_native_string_repeat() {
    let source = "10 PRINT STRING$(3,\"A\")\n20 PRINT STRING$(4,66)\n30 PRINT STRING$(4,CHR$(67))\n40 PRINT STRING$(5,LEFT$(\"HELLO\",1))\n50 PRINT STRING$(0,\"X\")\n60 PRINT STRING$(-1,\"X\")\n70 A$=STRING$(4,\"Z\")+\"!\"\n80 PRINT A$\n90 PRINT LEN(STRING$(5,\"Q\"))\n100 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb w3, [x5]"));
    assert!(asm.contains("ldrb w3, [x1]"));
}

#[test]
fn arm32_reclaims_print_only_allocated_outputs() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"A\"\n20 PRINT A$+\"B\"\n30 PRINT STRING$(4,\"X\")\n40 PRINT 1+1\n50 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp r11, #0"));
}

#[test]
fn arm64_reclaims_print_only_allocated_outputs() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"A\"\n20 PRINT A$+\"B\"\n30 PRINT STRING$(4,\"X\")\n40 PRINT 1+1\n50 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp x11, #0"));
}

#[test]
fn arm32_integer_min_str_uses_literal_without_negation_overflow() {
    let code = sophie_basic::arm::compile_program(
        "10 X%=-2147483648\n20 PRINT STR$(X%)\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let needle = b"-2147483648";
    assert!(code.bytes.windows(needle.len()).any(|w| w == needle));
}

#[test]
fn arm64_integer_min_str_uses_literal_without_negation_overflow() {
    let code = sophie_basic::arm::compile_program(
        "10 PRINT STR$(-9223372036854775808)\n20 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    let needle = b"-9223372036854775808";
    assert!(code.bytes.windows(needle.len()).any(|w| w == needle));
}

#[test]
fn arm32_val_rejects_overflow_without_wrapping() {
    let code = sophie_basic::arm::compile_program(
        "10 PRINT VAL(\"2147483647\")\n20 PRINT VAL(\"2147483648\")\n30 PRINT VAL(\"-2147483648\")\n40 PRINT VAL(\"-2147483649\")\n50 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("cmp r5"));
}

#[test]
fn arm64_val_rejects_overflow_without_wrapping() {
    let code = sophie_basic::arm::compile_program(
        "10 PRINT VAL(\"9223372036854775807\")\n20 PRINT VAL(\"9223372036854775808\")\n30 PRINT VAL(\"-9223372036854775808\")\n40 PRINT VAL(\"-9223372036854775809\")\n50 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("cmp x5"));
}

#[test]
fn arm32_compiles_native_1d_2d_string_arrays() {
    let source = "10 DIM A$(3)\n20 A$(1)=\"X\"\n30 PRINT A$(1)\n40 DIM B$(1,1)\n50 B$(1,1)=\"Y\"\n60 PRINT B$(1,1)\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    assert!(code.asm.join("\n").contains("ldr r1"));
}

#[test]
fn arm64_compiles_native_1d_2d_string_arrays() {
    let source = "10 DIM A$(3)\n20 A$(1)=\"X\"\n30 PRINT A$(1)\n40 DIM B$(1,1)\n50 B$(1,1)=\"Y\"\n60 PRINT B$(1,1)\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.join("\n").contains("ldr x1"));
}

#[test]
fn arm32_compiles_native_swap_numeric_and_string() {
    let code = sophie_basic::arm::compile_program(
        "10 X=1\n20 Y=2\n30 SWAP X,Y\n40 A$=\"A\"\n50 B$=\"B\"\n60 SWAP A$,B$\n70 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("swap") || code.asm.join("\n").contains("ldr r0"));
}

#[test]
fn arm64_compiles_native_swap_numeric_and_string() {
    let code = sophie_basic::arm::compile_program(
        "10 X=1\n20 Y=2\n30 SWAP X,Y\n40 A$=\"A\"\n50 B$=\"B\"\n60 SWAP A$,B$\n70 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    assert!(code.asm.join("\n").contains("ldr x0"));
}

#[test]
fn arm32_compiles_constant_expression_dim() {
    sophie_basic::arm::compile_program(
        "10 DIM A(1+1), B$(1+1,2*2)\n20 A(1)=42\n30 B$(1,1)=\"X\"\n40 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
}

#[test]
fn arm64_compiles_constant_expression_dim() {
    sophie_basic::arm::compile_program(
        "10 DIM A(1+1), B$(1+1,2*2)\n20 A(1)=42\n30 B$(1,1)=\"X\"\n40 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
}

#[test]
fn arm32_compiles_string_ordering() {
    let source = "10 IF \"A\"<\"B\" THEN PRINT \"OK\"\n20 IF \"A\">\"B\" THEN PRINT \"BAD\"\n30 IF \"A\"<=\"A\" THEN PRINT \"LE\"\n40 IF \"A\">=\"A\" THEN PRINT \"GE\"\n50 IF \"A\"<\"AA\" THEN PRINT \"PREFIX\"\n60 IF \"AA\">\"A\" THEN PRINT \"LONGER\"\n70 IF \"ABC\"<\"ABD\" THEN PRINT \"BYTE\"\n80 IF \"\"<\"A\" THEN PRINT \"EMPTY\"\n90 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_string_ordering() {
    let source = "10 IF \"A\"<\"B\" THEN PRINT \"OK\"\n20 IF \"A\">\"B\" THEN PRINT \"BAD\"\n30 IF \"A\"<=\"A\" THEN PRINT \"LE\"\n40 IF \"A\">=\"A\" THEN PRINT \"GE\"\n50 IF \"A\"<\"AA\" THEN PRINT \"PREFIX\"\n60 IF \"AA\">\"A\" THEN PRINT \"LONGER\"\n70 IF \"ABC\"<\"ABD\" THEN PRINT \"BYTE\"\n80 IF \"\"<\"A\" THEN PRINT \"EMPTY\"\n90 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_native_local_declarations() {
    sophie_basic::arm::compile_program(
        "10 DEF PROC P\n20 LOCAL X\n30 LOCAL A$,B$\n40 X=1\n50 A$=\"A\"\n60 ENDPROC\n70 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
}

#[test]
fn arm64_compiles_native_local_declarations() {
    sophie_basic::arm::compile_program(
        "10 DEF PROC P\n20 LOCAL X\n30 LOCAL A$,B$\n40 X=1\n50 A$=\"A\"\n60 ENDPROC\n70 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
}

#[test]
fn arm32_compiles_native_private_numeric_scalar() {
    let source = "10 DEF PROC COUNT\n20 PRIVATE X\n30 X=X+1\n40 PRINT X\n50 ENDPROC\n60 X=100\n70 PROC COUNT\n80 PROC COUNT\n90 PRINT X\n100 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_native_private_numeric_scalar() {
    let source = "10 DEF PROC COUNT\n20 PRIVATE X\n30 X=X+1\n40 PRINT X\n50 ENDPROC\n60 X=100\n70 PROC COUNT\n80 PROC COUNT\n90 PRINT X\n100 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_native_private_string_scalar() {
    let source = "10 DEF PROC P\n20 PRIVATE S$\n30 IF S$=\"\" THEN S$=\"HELLO\"\n40 PRINT S$\n50 S$=S$+\"!\"\n60 ENDPROC\n70 PROC P\n80 PROC P\n90 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_native_private_string_scalar() {
    let source = "10 DEF PROC P\n20 PRIVATE S$\n30 IF S$=\"\" THEN S$=\"HELLO\"\n40 PRINT S$\n50 S$=S$+\"!\"\n60 ENDPROC\n70 PROC P\n80 PROC P\n90 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_swap_private_numeric_and_string() {
    sophie_basic::arm::compile_program(
        "10 DEF PROC P\n20 PRIVATE X\n30 PRIVATE Y\n40 PRIVATE A$\n50 PRIVATE B$\n60 SWAP X,Y\n70 SWAP A$,B$\n80 ENDPROC\n",
        ArmMode::Arm32,
    )
    .unwrap();
}

#[test]
fn arm64_compiles_swap_private_numeric_and_string() {
    sophie_basic::arm::compile_program(
        "10 DEF PROC P\n20 PRIVATE X\n30 PRIVATE S$\n40 X=1\n50 S$=\"A\"\n60 SWAP X,X\n70 SWAP S$,S$\n80 ENDPROC\n",
        ArmMode::Arm64,
    )
    .unwrap();
}

#[test]
fn arm32_compiles_whole_array_swap() {
    let source = "10 DIM A(1),B(1)\n20 SWAP A,B\n30 DIM S$(1,1),T$(1,1)\n40 SWAP S$,T$\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_whole_array_swap() {
    let source = "10 DIM A(1),B(1)\n20 SWAP A,B\n30 DIM S$(1,1),T$(1,1)\n40 SWAP S$,T$\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_array_element_swap_numeric_and_string() {
    let source = "10 DIM A(1),B(1)\n20 SWAP A(1),B(1)\n30 DIM S$(1,1),T$(1,1)\n40 SWAP S$(1,1),T$(1,1)\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_array_element_swap_numeric_and_string() {
    let source = "10 DIM A(1),B(1)\n20 SWAP A(1),B(1)\n30 DIM S$(1,1),T$(1,1)\n40 SWAP S$(1,1),T$(1,1)\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm64_compiles_abs_and_sgn() {
    let source = "10 X=-3\n20 PRINT ABS(X);SGN(X);SGN(0);SGN(5)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_abs_and_sgn() {
    let source = "10 X=-3\n20 PRINT ABS(X);SGN(X);SGN(0);SGN(5)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_not() {
    let source = "10 A=0\n20 PRINT NOT A;NOT 1\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_not() {
    let source = "10 A=0\n20 PRINT NOT A;NOT 1\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_div_and_mod() {
    let source = "10 PRINT 10 DIV 3;10 MOD 3;(-7) DIV 2;(-7) MOD 2\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_div_and_mod() {
    let source = "10 PRINT 10 DIV 3;10 MOD 3;(-7) DIV 2;(-7) MOD 2\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_and_or() {
    let source = "10 A=1\n20 B=0\n30 PRINT (A AND 5);(B AND 5);(B OR 5);(B OR 0)\n40 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_and_or() {
    let source = "10 A=1\n20 B=0\n30 PRINT (A AND 5);(B AND 5);(B OR 5);(B OR 0)\n40 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_compare_in_expression() {
    let source = "10 X=5\n20 PRINT (X>3);(X=3);(X<10)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_compare_in_expression() {
    let source = "10 X=5\n20 PRINT (X>3);(X=3);(X<10)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_true_false_constants() {
    let source = "10 PRINT TRUE;FALSE;(TRUE AND 1)\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_true_false_constants() {
    let source = "10 PRINT TRUE;FALSE;(TRUE AND 1)\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}
#[test]
fn arm64_compiles_exit_for_while_repeat() {
    let source = "10 FOR I=1 TO 10\n20 EXIT FOR\n30 NEXT\n40 J=0\n50 WHILE J<10\n60 J=J+1\n70 EXIT WHILE\n80 ENDWHILE\n90 REPEAT\n100 EXIT REPEAT\n110 UNTIL 0\n120 PRINT I;J\n130 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_exit_for_while_repeat() {
    let source = "10 FOR I=1 TO 10\n20 EXIT FOR\n30 NEXT\n40 J=0\n50 WHILE J<10\n60 J=J+1\n70 EXIT WHILE\n80 ENDWHILE\n90 REPEAT\n100 EXIT REPEAT\n110 UNTIL 0\n120 PRINT I;J\n130 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}
#[test]
fn arm64_compiles_exit_proc_and_fn() {
    let source = "10 PROCfoo\n20 PRINT FNbar(2)\n30 END\n40 DEF PROCfoo\n50 PRINT 1\n60 EXIT PROC\n70 PRINT 9\n80 ENDPROC\n90 DEF FNbar(X)\n100 EXIT FN\n110 =X+100\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_exit_proc_and_fn() {
    let source = "10 PROCfoo\n20 PRINT FNbar(2)\n30 END\n40 DEF PROCfoo\n50 PRINT 1\n60 EXIT PROC\n70 PRINT 9\n80 ENDPROC\n90 DEF FNbar(X)\n100 EXIT FN\n110 =X+100\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}
#[test]
fn arm64_compiles_exit_string_fn_default() {
    let source =
        "10 PRINT \"X\";FNbar$(2);\"Y\"\n20 END\n30 DEF FNbar$(X)\n40 EXIT FN\n50 =\"HELLO\"\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_exit_string_fn_default() {
    let source =
        "10 PRINT \"X\";FNbar$(2);\"Y\"\n20 END\n30 DEF FNbar$(X)\n40 EXIT FN\n50 =\"HELLO\"\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_numeric_case() {
    let source = "10 X=2\n20 CASE X OF\n30 WHEN 1: PRINT 1\n40 WHEN 2,3: PRINT 2\n50 WHEN IS >= 10: PRINT 3\n60 OTHERWISE: PRINT 0\n70 ENDCASE\n80 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_numeric_case() {
    let source = "10 X=2\n20 CASE X OF\n30 WHEN 1: PRINT 1\n40 WHEN 2,3: PRINT 2\n50 WHEN IS >= 10: PRINT 3\n60 OTHERWISE: PRINT 0\n70 ENDCASE\n80 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_string_case() {
    let source = "10 S$=\"b\"\n20 CASE S$ OF\n30 WHEN \"a\": PRINT 1\n40 WHEN \"b\": PRINT 2\n50 OTHERWISE: PRINT 0\n60 ENDCASE\n70 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_string_case() {
    let source = "10 S$=\"b\"\n20 CASE S$ OF\n30 WHEN \"a\": PRINT 1\n40 WHEN \"b\": PRINT 2\n50 OTHERWISE: PRINT 0\n60 ENDCASE\n70 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_case_range_and_block_body() {
    let source = "10 X=5\n20 Y=0\n30 CASE X OF\n40 WHEN 1 TO 3: Y=1\n50 WHEN 4 TO 6\n60 Y=2\n70 OTHERWISE: Y=3\n80 ENDCASE\n90 PRINT Y\n100 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_case_range_and_block_body() {
    let source = "10 X=5\n20 Y=0\n30 CASE X OF\n40 WHEN 1 TO 3: Y=1\n50 WHEN 4 TO 6\n60 Y=2\n70 OTHERWISE: Y=3\n80 ENDCASE\n90 PRINT Y\n100 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_string_case_range_and_compare() {
    let source = "10 S$=\"m\"\n20 CASE S$ OF\n30 WHEN \"a\" TO \"k\": PRINT 1\n40 WHEN IS > \"k\": PRINT 2\n50 OTHERWISE: PRINT 0\n60 ENDCASE\n70 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_string_case_range_and_compare() {
    let source = "10 S$=\"m\"\n20 CASE S$ OF\n30 WHEN \"a\" TO \"k\": PRINT 1\n40 WHEN IS > \"k\": PRINT 2\n50 OTHERWISE: PRINT 0\n60 ENDCASE\n70 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_data_read_restore() {
    let source = "10 DATA \"alpha\",42,-7\n20 READ A$,N,M\n30 RESTORE\n40 READ B$,N2\n50 RESTORE 10\n60 READ C$\n70 PRINT A$;N;M;B$;N2;C$\n80 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_data_read_restore() {
    let source = "10 DATA \"alpha\",42,-7\n20 READ A$,N,M\n30 RESTORE\n40 READ B$,N2\n50 RESTORE 10\n60 READ C$\n70 PRINT A$;N;M;B$;N2;C$\n80 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_inline_case_proc_calls() {
    let source = "10 X=2\n20 CASE X OF\n30 WHEN 1: PROCsay(1)\n40 WHEN 2: PROCsay(2): PROCinc(RETURN X)\n50 OTHERWISE: PROCsay(0)\n60 ENDCASE\n70 PRINT X\n80 END\n90 DEF PROCsay(N)\n100 PRINT N\n110 ENDPROC\n120 DEF PROCinc(RETURN Y)\n130 Y=Y+10\n140 ENDPROC\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_inline_case_proc_calls() {
    let source = "10 X=2\n20 CASE X OF\n30 WHEN 1: PROCsay(1)\n40 WHEN 2: PROCsay(2): PROCinc(RETURN X)\n50 OTHERWISE: PROCsay(0)\n60 ENDCASE\n70 PRINT X\n80 END\n90 DEF PROCsay(N)\n100 PRINT N\n110 ENDPROC\n120 DEF PROCinc(RETURN Y)\n130 Y=Y+10\n140 ENDPROC\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_input() {
    let source = "10 INPUT A\n20 INPUT B$\n30 INPUT C,D$\n40 PRINT A;B$;C;D$\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_input() {
    let source = "10 INPUT A\n20 INPUT B$\n30 INPUT C,D$\n40 PRINT A;B$;C;D$\n50 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_goto_gosub_end() {
    let source = "10 X=0\n20 X=X+1\n30 IF X<3 THEN\n40 GOTO 20\n50 ENDIF\n60 GOSUB 110\n70 PRINT X\n80 END\n90 PRINT 999\n100 END\n110 X=X+10\n120 RETURN\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_goto_gosub_end() {
    let source = "10 X=0\n20 X=X+1\n30 IF X<3 THEN\n40 GOTO 20\n50 ENDIF\n60 GOSUB 110\n70 PRINT X\n80 END\n90 PRINT 999\n100 END\n110 X=X+10\n120 RETURN\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_shared_globals_from_proc() {
    let source = "10 X=5\n20 S$=\"hi\"\n30 PROCchg\n40 PRINT X;S$;FNadd(1)\n50 END\n60 DEF PROCchg\n70 X=X+1\n80 S$=S$+\"!\"\n90 ENDPROC\n100 DEF FNadd(V)\n110 =V+X\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_shared_globals_from_proc() {
    let source = "10 X=5\n20 S$=\"hi\"\n30 PROCchg\n40 PRINT X;S$;FNadd(1)\n50 END\n60 DEF PROCchg\n70 X=X+1\n80 S$=S$+\"!\"\n90 ENDPROC\n100 DEF FNadd(V)\n110 =V+X\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_global_shadowing() {
    let source = "10 X=100\n20 PRINT FNf(1)\n30 PROCp\n40 PRINT X\n50 END\n60 DEF FNf(X)\n70 =X+1\n80 DEF PROCp\n90 LOCAL X\n100 X=7\n110 PRINT X\n120 ENDPROC\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_global_shadowing() {
    let source = "10 X=100\n20 PRINT FNf(1)\n30 PROCp\n40 PRINT X\n50 END\n60 DEF FNf(X)\n70 =X+1\n80 DEF PROCp\n90 LOCAL X\n100 X=7\n110 PRINT X\n120 ENDPROC\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_shared_arrays_from_proc() {
    let source = "10 DIM A(3)\n20 DIM S$(2)\n30 DIM M(2,3)\n40 DIM T$(1,2)\n50 A(1)=10\n60 S$(1)=\"hi\"\n70 M(1,2)=7\n80 T$(1,2)=\"yo\"\n90 PROCp\n100 PRINT A(1);S$(1);M(1,2);T$(1,2)\n110 END\n120 DEF PROCp\n130 A(2)=99\n140 S$(2)=\"!\"\n150 M(2,0)=9\n160 T$(0,0)=\"z\"\n170 SWAP A,B\n180 ENDPROC\n190 DIM B(3)\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_shared_arrays_from_proc() {
    let source = "10 DIM A(3)\n20 DIM S$(2)\n30 DIM M(2,3)\n40 DIM T$(1,2)\n50 A(1)=10\n60 S$(1)=\"hi\"\n70 M(1,2)=7\n80 T$(1,2)=\"yo\"\n90 PROCp\n100 PRINT A(1);S$(1);M(1,2);T$(1,2)\n110 END\n120 DEF PROCp\n130 A(2)=99\n140 S$(2)=\"!\"\n150 M(2,0)=9\n160 T$(0,0)=\"z\"\n170 SWAP A,B\n180 ENDPROC\n190 DIM B(3)\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_file_channels() {
    let source = "10 F=OPENOUT(\".tmp-arm/data.txt\")\n20 PRINT#F,\"alpha,\";42\n30 CLOSE#F\n40 G=OPENIN(\".tmp-arm/data.txt\")\n50 INPUT#G,A$,N\n60 CLOSE#G\n70 H=OPENUP(\".tmp-arm/data2.txt\")\n80 PRINT#H,\"x\"\n90 CLOSE#0\n100 PRINT A$;N\n110 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_file_channels() {
    let source = "10 F=OPENOUT(\".tmp-arm/data.txt\")\n20 PRINT#F,\"alpha,\";42\n30 CLOSE#F\n40 G=OPENIN(\".tmp-arm/data.txt\")\n50 INPUT#G,A$,N\n60 CLOSE#G\n70 H=OPENUP(\".tmp-arm/data2.txt\")\n80 PRINT#H,\"x\"\n90 CLOSE#0\n100 PRINT A$;N\n110 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_on_error_goto() {
    let source = "10 ON ERROR GOTO 100\n20 ERROR 42,\"boom\"\n30 END\n100 PRINT \"CAUGHT\";ERR;ERL;REPORT$\n110 ON ERROR OFF\n120 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_on_error_goto() {
    let source = "10 ON ERROR GOTO 100\n20 ERROR 42,\"boom\"\n30 END\n100 PRINT \"CAUGHT\";ERR;ERL;REPORT$\n110 ON ERROR OFF\n120 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_on_error_print_handler() {
    let source = "10 ON ERROR PRINT \"caught\"\n20 ERROR 1,\"x\"\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_on_error_print_handler() {
    let source = "10 ON ERROR PRINT \"caught\"\n20 ERROR 1,\"x\"\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm_compiles_on_error_local_and_restore_error() {
    // Native treats LOCAL handlers like global ones (documented
    // limitation); RESTORE ERROR restores the previous handler.
    let source = "10 ON ERROR GOTO 100\n20 ON ERROR LOCAL PRINT \"L\";ERR\n30 RESTORE ERROR\n40 ERROR 1,\"x\"\n50 END\n100 PRINT \"G\"\n110 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_pow_and_int() {
    let source =
        "10 PRINT 2^10;2^0;0^5;(-3)^3;INT(42);INT(-7)\n20 X%=3\n30 PRINT X%^4;2^(1+2)\n40 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_pow_and_int() {
    let source =
        "10 PRINT 2^10;2^0;0^5;(-3)^3;INT(42);INT(-7)\n20 X%=3\n30 PRINT X%^4;2^(1+2)\n40 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_rnd() {
    let source = "10 PRINT RND(6);RND(100);RND(-6);RND()\n20 X=RND(10)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_rnd() {
    let source = "10 PRINT RND(6);RND(100);RND(-6);RND()\n20 X=RND(10)\n30 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_round_and_eval() {
    let source = "10 PRINT ROUND(42);ROUND(12350,-2);ROUND(1234,2);EVAL(\"3*4+1\")\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_compiles_round_and_eval() {
    let source = "10 PRINT ROUND(42);ROUND(12350,-2);ROUND(1234,2);EVAL(\"3*4+1\")\n20 END\n";
    sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_rejects_nonliteral_eval() {
    let source = "10 A$=\"1+2\"\n20 PRINT EVAL(A$)\n30 END\n";
    assert!(sophie_basic::arm::compile_program(source, ArmMode::Arm64).is_err());
}

#[test]
fn arm64_baremetal_elf_has_virt_entry() {
    let bytes = sophie_basic::arm::compile_program_baremetal_elf(
        "10 PRINT \"HELLO\"\n20 END\n",
        ArmMode::Arm64,
    )
    .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 2); // 64-bit
    let entry = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
    assert_eq!(entry, 0x4000_0000 + 120);
    assert!(bytes.windows(5).any(|w| w == b"HELLO"));
}

#[test]
fn arm32_baremetal_elf_has_virt_entry() {
    let bytes = sophie_basic::arm::compile_program_baremetal_elf(
        "10 PRINT \"HELLO\"\n20 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 1); // 32-bit
    let entry = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    assert_eq!(entry, 0x4000_0000 + 84);
    assert!(bytes.windows(5).any(|w| w == b"HELLO"));
}

#[test]
fn arm64_baremetal_compiles_concat_and_repeat() {
    let source = "10 A$=\"HELLO\"\n20 PRINT A$+\"!\";STRING$(3,\"X\");LEFT$(A$+\"?\",2)\n30 END\n";
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_baremetal_compiles_concat_and_repeat() {
    let source = "10 A$=\"HELLO\"\n20 PRINT A$+\"!\";STRING$(3,\"X\");LEFT$(A$+\"?\",2)\n30 END\n";
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_baremetal_compiles_input() {
    let source = "10 INPUT A\n20 INPUT B$\n30 PRINT A;B$\n40 END\n";
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_baremetal_compiles_input() {
    let source = "10 INPUT A\n20 INPUT B$\n30 PRINT A;B$\n40 END\n";
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_compiles_usr_and_call() {
    let source = "10 PRINT USR(0)\n20 CALL 0\n30 PRINT 7\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("blr x11"), "{asm}");
}

#[test]
fn arm32_compiles_usr_and_call() {
    let source = "10 PRINT USR(0)\n20 CALL 0\n30 PRINT 7\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("blx r11"), "{asm}");
}

#[test]
fn arm64_compiles_usr_in_expression_and_baremetal() {
    let source = "10 A=USR(0)+1\n20 PRINT A\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.join("\n").contains("blr x11"));
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm32).unwrap();
}

#[test]
fn usr_rejects_wrong_arg_count() {
    assert!(sophie_basic::arm::compile_program("10 PRINT USR(0,1)\n", ArmMode::Arm64).is_err());
    assert!(sophie_basic::arm::compile_program("10 PRINT USR()\n", ArmMode::Arm32).is_err());
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn arm64_native_asm_explicit_address() {
    let source = "10 DIM code 64\n20 ASM code\n30 MOV X0,#42\n40 RET\n50 ENDASM\n60 PRINT USR(code)\n70 CALL code\n80 PRINT 7\n90 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    // Runtime byte-copy loop staging the assembled blob.
    assert!(asm.contains("ldrb w4, [x1]"), "{asm}");
    assert!(asm.contains("strb w4, [x2]"), "{asm}");
    assert!(asm.contains("blr x11"), "{asm}");
    // MOV X0,#42 (movz) followed by RET, staged in the image.
    assert!(contains_bytes(&code.bytes, &[0x40, 0x05, 0x80, 0xD2]));
    assert!(contains_bytes(&code.bytes, &[0xC0, 0x03, 0x5F, 0xD6]));
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_native_asm_explicit_address() {
    let source = "10 DIM code 64\n20 ASM code\n30 MOV R0,#42\n40 BX LR\n50 ENDASM\n60 PRINT USR(code)\n70 CALL code\n80 PRINT 7\n90 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb r4, [r1]"), "{asm}");
    assert!(asm.contains("strb r4, [r2]"), "{asm}");
    assert!(asm.contains("blx r11"), "{asm}");
    assert!(contains_bytes(&code.bytes, &[0x2A, 0x00, 0xA0, 0xE3]));
    assert!(contains_bytes(&code.bytes, &[0x1E, 0xFF, 0x2F, 0xE1]));
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm32).unwrap();
}

#[test]
fn arm64_native_asm_p_percent_cave() {
    // P% readable before any ASM; S% captures the cave base; the
    // no-address ASM copies there and advances P% past the block.
    let source = "10 PRINT P%\n20 S%=P%\n30 ASM\n40 MOV X0,#9\n50 RET\n60 ENDASM\n70 PRINT USR(S%)\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("ldrb w4, [x1]"), "{asm}");
    assert!(asm.contains("blr x11"), "{asm}");
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm64).unwrap();
}

#[test]
fn arm32_native_asm_p_percent_cave() {
    let source = "10 PRINT P%\n20 S%=P%\n30 ASM\n40 MOV R0,#9\n50 BX LR\n60 ENDASM\n70 PRINT USR(S%)\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("strb r4, [r2]"), "{asm}");
    assert!(asm.contains("blx r11"), "{asm}");
    sophie_basic::arm::compile_program_baremetal_elf(source, ArmMode::Arm32).unwrap();
}

#[test]
fn native_asm_rejects_other_mode_mnemonics() {
    // X0 is not an ARM32 register: assembly must fail at compile time.
    let source = "10 DIM code 64\n20 ASM code\n30 MOV X0,#1\n40 ENDASM\n50 END\n";
    assert!(sophie_basic::arm::compile_program(source, ArmMode::Arm32).is_err());
    // And R0 is not an AArch64 register.
    let source = "10 DIM code 64\n20 ASM code\n30 MOV R0,#1\n40 ENDASM\n50 END\n";
    assert!(sophie_basic::arm::compile_program(source, ArmMode::Arm64).is_err());
}

#[test]
fn arm64_compiles_on_goto_gosub_and_else_if() {
    let goto_src = "10 X=2\n20 ON X GOTO 100,200\n30 PRINT \"bad\"\n40 END\n100 PRINT \"one\"\n110 END\n200 PRINT \"two\"\n210 END\n";
    let code = sophie_basic::arm::compile_program(goto_src, ArmMode::Arm64).unwrap();
    assert!(
        code.asm.join("\n").contains("cmp x0, #1"),
        "{}",
        code.asm.join("\n")
    );
    sophie_basic::arm::compile_program(goto_src, ArmMode::Arm32).unwrap();
    let gosub_src = "10 X=1\n20 ON X GOSUB 100,200\n30 PRINT \"done\"\n40 END\n100 PRINT \"one\"\n110 RETURN\n200 PRINT \"two\"\n210 RETURN\n";
    sophie_basic::arm::compile_program(gosub_src, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program(gosub_src, ArmMode::Arm32).unwrap();
    let elseif_src = "10 X=2\n20 IF X=1 THEN\n30 PRINT \"one\"\n40 ELSE IF X=2 THEN\n50 PRINT \"two\"\n60 ELSE\n70 PRINT \"other\"\n80 ENDIF\n90 END\n";
    sophie_basic::arm::compile_program(elseif_src, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program(elseif_src, ArmMode::Arm32).unwrap();
    sophie_basic::arm::compile_program_baremetal_elf(gosub_src, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program_baremetal_elf(elseif_src, ArmMode::Arm32).unwrap();
}

#[test]
fn arm_compiles_line_input_forms() {
    let console_src = "10 LINE INPUT A$\n20 PRINT A$\n30 END\n";
    sophie_basic::arm::compile_program(console_src, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program(console_src, ArmMode::Arm32).unwrap();
    sophie_basic::arm::compile_program_baremetal_elf(console_src, ArmMode::Arm64).unwrap();
    let file_src = "10 F=OPENIN(\"x.txt\")\n20 LINE INPUT#F,A$\n30 PRINT A$\n40 END\n";
    sophie_basic::arm::compile_program(file_src, ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program(file_src, ArmMode::Arm32).unwrap();
    // Baremetal has no file channels; numeric LINE INPUT targets
    // have no native slot form.
    assert!(sophie_basic::arm::compile_program_baremetal_elf(file_src, ArmMode::Arm64).is_err());
    assert!(sophie_basic::arm::compile_program(
        "10 LINE INPUT A\n20 PRINT A\n30 END\n",
        ArmMode::Arm64
    )
    .is_err());
    // ON targets must be literal line numbers.
    assert!(sophie_basic::arm::compile_program(
        "10 X=MEOW\n20 ON 1 GOTO X\n30 END\n",
        ArmMode::Arm64
    )
    .is_err());
}

#[test]
fn arm_compiles_float_arithmetic_for_arrays_fns_and_loops() {
    // Plain numeric variables/arrays/params are f64 cells; % stay int.
    let source = "10 X=1.5\n20 PRINT X;X*2;X+0.25;1/3;22/7;PI;SQR(2);INT(-1.5)\n30 FOR I=0.5 TO 2\n40 PRINT I\n50 NEXT\n60 DIM A(2)\n70 A(0)=1.5\n80 A(1)=2.5\n90 PRINT A(0)+A(1)\n100 PRINT FNf(1.5)\n110 PROCp(1.5)\n120 END\n130 DEF FNf(X)\n140 =X*2\n150 ENDFUNCTION\n160 DEF PROCp(X)\n170 PRINT X*2\n180 ENDPROC\n";
    for mode in [ArmMode::Arm64, ArmMode::Arm32] {
        sophie_basic::arm::compile_program(source, mode).unwrap();
        sophie_basic::arm::compile_program_baremetal_elf(source, mode).unwrap();
    }
    let asm64 = sophie_basic::arm::compile_program(source, ArmMode::Arm64)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm64.contains("fMul"), "{asm64}");
    assert!(asm64.contains("frintm d"), "{asm64}");
    let asm32 = sophie_basic::arm::compile_program(source, ArmMode::Arm32)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm32.contains("vMul.f64"), "{asm32}");
    assert!(asm32.contains("vmrs r12, fpscr"), "{asm32}");
}

#[test]
fn arm_compiles_float_trig_exp_log_and_pow() {
    for name in ["SIN", "COS", "TAN", "ATN", "EXP", "LN", "LOG", "ACS", "ASN"] {
        let source = format!("10 PRINT {name}(1)\n20 END\n");
        sophie_basic::arm::compile_program(&source, ArmMode::Arm64).unwrap();
        sophie_basic::arm::compile_program(&source, ArmMode::Arm32).unwrap();
        sophie_basic::arm::compile_program_baremetal_elf(&source, ArmMode::Arm64).unwrap();
        sophie_basic::arm::compile_program_baremetal_elf(&source, ArmMode::Arm32).unwrap();
    }
    // Float ^ compiles (integral exponents by squaring, general
    // via exp/ln); integer ^ path still compiles via literals/%.
    sophie_basic::arm::compile_program("10 PRINT 2.5^2\n20 END\n", ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program("10 X=3\n20 PRINT X^4\n30 END\n", ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program("10 PRINT 2^10\n20 END\n", ArmMode::Arm64).unwrap();
    sophie_basic::arm::compile_program("10 A%=2\n20 PRINT A%^10\n30 END\n", ArmMode::Arm32)
        .unwrap();
    // FP instruction markers: quadrant reduction uses frintm-style
    // floor on Arm64 and vcmp/VFP ops on Arm32.
    let asm64 = sophie_basic::arm::compile_program("10 PRINT SIN(1)\n20 END\n", ArmMode::Arm64)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm64.contains("fmul") || asm64.contains("fMul"), "{asm64}");
    let asm32 = sophie_basic::arm::compile_program("10 PRINT SIN(1)\n20 END\n", ArmMode::Arm32)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm32.contains("vcmp.f64"), "{asm32}");
}

#[test]
fn arm_compiles_float_data_datums() {
    for mode in [ArmMode::Arm64, ArmMode::Arm32] {
        sophie_basic::arm::compile_program(
            "10 DATA 1.5,-2.25,42,\"3.5\"\n20 READ A,B,C%,D\n30 PRINT A;B;C%;D\n40 END\n",
            mode,
        )
        .unwrap();
        sophie_basic::arm::compile_program_baremetal_elf(
            "10 DATA 1.5\n20 READ X\n30 PRINT X\n40 END\n",
            mode,
        )
        .unwrap();
    }
}

#[test]
fn arm_compiles_float_print_str_and_val() {
    let source = "10 X=VAL(\"2.5\")\n20 PRINT X;X+1;STR$(X);VAL(\"12abc\")\n30 PRINT 1E20;1E-5;-0.001\n40 END\n";
    for mode in [ArmMode::Arm64, ArmMode::Arm32] {
        sophie_basic::arm::compile_program(source, mode).unwrap();
        sophie_basic::arm::compile_program_baremetal_elf(source, mode).unwrap();
    }
}

#[test]
fn native_dim_bytes_requires_positive_constant_size() {
    assert!(
        sophie_basic::arm::compile_program("10 N=64\n20 DIM code N\n30 END\n", ArmMode::Arm64)
            .is_err()
    );
    assert!(sophie_basic::arm::compile_program("10 DIM code 0\n20 END\n", ArmMode::Arm32).is_err());
}
