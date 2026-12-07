use sophie_basic::arm::{backend_policy, compile_numeric, ArmMode};
use sophie_basic::parser::parse_expression;

fn compile(expr: &str, mode: ArmMode) -> Vec<u8> {
    let expr = parse_expression(expr).unwrap();
    compile_numeric(&expr, mode).unwrap().bytes
}

#[test]
fn arm64_mov_and_ret_encoding() {
    assert_eq!(
        compile("42", ArmMode::Arm64),
        [0x40, 0x05, 0x80, 0xD2, 0xC0, 0x03, 0x5F, 0xD6]
    );
}

#[test]
fn arm32_movw_and_bx_encoding() {
    assert_eq!(
        compile("42", ArmMode::Arm32),
        [0x2A, 0x00, 0x00, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]
    );
}

#[test]
fn arm_codegen_compiles_arithmetic_expression() {
    let bytes = compile("2+3*4", ArmMode::Arm64);
    assert!(bytes.len() >= 20);
    let asm = compile_numeric(&parse_expression("2+3*4").unwrap(), ArmMode::Arm64)
        .unwrap()
        .asm
        .join("\n");
    assert!(asm.contains("mul x1, x1, x2"));
    assert!(asm.contains("add x0, x0, x1"));
}

#[test]
fn policy_is_explicit() {
    assert!(backend_policy().contains("native compiler"));
}

#[test]
fn arm_compiles_numeric_assignments() {
    let source = "10 X=2+3*4\n20 Y=X+1\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.iter().any(|line| line.contains("str x0, [sp")));
    assert!(code.asm.iter().any(|line| line.contains("ldr x0, [sp")));
    assert!(code.asm.iter().any(|line| line.contains("mul")));
    assert!(code.asm.iter().any(|line| line.contains("ret")));
}

#[test]
fn arm32_compiles_numeric_assignments() {
    let source = "10 X=2+3*4\n20 Y=X+1\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    assert!(code.asm.iter().any(|line| line.contains("str r0, [sp")));
    assert!(code.asm.iter().any(|line| line.contains("ldr r0, [sp")));
    assert!(code.asm.iter().any(|line| line.contains("bx lr")));
}

#[test]
fn arm64_compiles_inline_if() {
    let source = "10 X=1\n20 IF X=1 THEN Y=2 ELSE Y=3\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp x0, x1"));
    assert!(asm.contains("L"));
    assert!(asm.contains("ret"));
}

#[test]
fn arm32_compiles_inline_if() {
    let source = "10 X=1\n20 IF X=1 THEN Y=2 ELSE Y=3\n30 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp r0, r1"));
    assert!(asm.contains("bx lr"));
}

#[test]
fn arm64_compiles_for_loop() {
    let source = "10 X=0\n20 FOR I=1 TO 3\n30 X=X+I\n40 NEXT I\n50 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp x0, x1"));
    assert!(asm.contains("b."));
    assert!(asm.contains("ret"));
}

#[test]
fn arm64_compiles_block_if() {
    let source = "10 X=1\n20 IF X=1 THEN\n30 Y=2\n40 ELSE\n50 Y=3\n60 ENDIF\n70 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("cmp x0, x1"));
    assert!(asm.contains("L"));
}

#[test]
fn arm64_compiles_while_and_repeat() {
    let source =
        "10 X=0\n20 WHILE X<2\n30 X=X+1\n40 ENDWHILE\n50 REPEAT\n60 X=X-1\n70 UNTIL X=0\n80 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    assert!(code.asm.iter().any(|line| line.starts_with("cmp")));
    assert!(code.asm.iter().any(|line| line.contains("b.")));
}

#[test]
fn arm64_compiles_native_function_call() {
    let source = "10 X=FNADD(2,3)\n20 END\n100 DEF FNADD(A,B)\n110 =A+B\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("add x0, x0, x1"));
    assert!(asm.matches("ret").count() >= 2);
}

#[test]
fn arm32_compiles_native_function_call() {
    let source = "10 X=FNADD(2,3)\n20 END\n100 DEF FNADD(A,B)\n110 =A+B\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("bl L"));
    assert!(asm.contains("add r0, r0, r1"));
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
    assert!(asm.contains("str x0, [x2]"));
    assert!(asm.contains("ldr x0, [x2]"));
}

#[test]
fn arm32_compiles_native_array() {
    let source = "10 DIM A(2)\n20 A(1)=42\n30 X=A(1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r0, [r2]"));
    assert!(asm.contains("ldr r0, [r2]"));
}

#[test]
fn arm64_compiles_2d_array() {
    let source = "10 DIM A(1,2)\n20 A(0,1)=42\n30 X=A(0,1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("mul"));
    assert!(asm.contains("str x0, [x2]"));
    assert!(asm.contains("ldr x0, [x2]"));
}

#[test]
fn arm32_compiles_2d_array() {
    let source = "10 DIM A(1,2)\n20 A(0,1)=42\n30 X=A(0,1)\n40 END\n";
    let code = sophie_basic::arm::compile_program(source, ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("mul"));
    assert!(asm.contains("str r0, [r2]"));
}

#[test]
fn arm64_compiles_native_string_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm64).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("adr x1"));
    assert!(asm.contains("svc #0"));
    assert!(code.bytes.ends_with(b"HELLO\n"));
}

#[test]
fn arm32_compiles_native_string_print() {
    let code =
        sophie_basic::arm::compile_program("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm32).unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("add r1, pc"));
    assert!(asm.contains("svc #0"));
    assert!(code.bytes.ends_with(b"HELLO\n"));
}

#[test]
fn arm64_elf_has_header_and_data() {
    let bytes =
        sophie_basic::arm::compile_program_elf("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm64)
            .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 2); // 64-bit
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 183); // AArch64
    assert!(bytes.ends_with(b"HELLO\n"));
}

#[test]
fn arm32_elf_has_header_and_data() {
    let bytes =
        sophie_basic::arm::compile_program_elf("10 PRINT \"HELLO\"\n20 END\n", ArmMode::Arm32)
            .unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(bytes[4], 1); // 32-bit
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 40); // ARM
    assert!(bytes.ends_with(b"HELLO\n"));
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
    assert!(asm.contains("udiv r1, r0, r3"));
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
    assert!(asm.contains("str x1, [sp"));
    assert!(asm.contains("ldr x1, [sp"));
    assert!(asm.contains("svc #0"));
    assert!(code.bytes.ends_with(b"HELLO\n"));
}

#[test]
fn arm32_compiles_native_string_variable_print() {
    let code = sophie_basic::arm::compile_program(
        "10 A$=\"HELLO\"\n20 PRINT A$\n30 END\n",
        ArmMode::Arm32,
    )
    .unwrap();
    let asm = code.asm.join("\n");
    assert!(asm.contains("str r1, [sp"));
    assert!(asm.contains("ldr r1, [sp"));
    assert!(asm.contains("svc #0"));
    assert!(code.bytes.ends_with(b"HELLO\n"));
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
    assert!(asm.contains("ldr x0, [sp")); // load len slot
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
    assert!(asm.contains("ldr r0, [sp"));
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
    assert!(asm.contains("strb w0, [sp]"));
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
    assert!(asm.contains("strb r0, [sp]"));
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
