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
