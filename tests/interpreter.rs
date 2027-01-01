// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use sophie_basic::platform::ConsoleIO;
use sophie_basic::runtime::{Runtime, Session};
use sophie_basic::{parse_program, run_source};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Clone)]
struct CaptureConsole {
    input: VecDeque<String>,
    captured: Rc<RefCell<Vec<u8>>>,
}

impl ConsoleIO for CaptureConsole {
    fn write(&mut self, bytes: &[u8]) {
        self.captured.borrow_mut().extend_from_slice(bytes);
    }

    fn read_line(&mut self) -> Option<String> {
        self.input.pop_front()
    }
}

#[test]
fn runtime_runs_on_custom_console() {
    let program = parse_program("10 INPUT A\n20 PRINT A*2\n").unwrap();
    let captured = Rc::new(RefCell::new(Vec::new()));
    let console = CaptureConsole {
        input: VecDeque::from(["21".to_string()]),
        captured: Rc::clone(&captured),
    };
    let output = Runtime::with_console_io(&program, console).run().unwrap();
    // Rendering consoles buffer no output of their own.
    assert_eq!(output, "");
    assert_eq!(
        String::from_utf8_lossy(&captured.borrow()),
        "?         42\n"
    );
}

fn run(source: &str) -> String {
    run_source(source, Vec::new()).unwrap()
}

#[test]
fn prints_arithmetic_and_strings() {
    assert_eq!(
        run("10 PRINT 2+3*4\n20 PRINT \"SOPHIE\";\" BASIC\"\n"),
        "        14\nSOPHIE BASIC\n"
    );
}

#[test]
fn variables_and_suffixes() {
    assert_eq!(
        run("10 A=2:B=3\n20 S$=\"SOPHIE\"\n30 PRINT A+B;S$\n40 N%=3.9\n50 PRINT N%\n"),
        // % variables round half-up (3.9 -> 4), as in the original.
        "         5SOPHIE\n         4\n"
    );
}

#[test]
fn if_then_else() {
    let source = r#"
10 X=2
20 IF X=1 THEN PRINT "one" ELSE PRINT "other"
30 IF X=2 THEN PRINT "two"
"#;
    assert_eq!(run(source), "other\ntwo\n");
}

#[test]
fn for_next() {
    let source = r#"
10 T=0
20 FOR I=1 TO 5
30 T=T+I
40 NEXT I
50 PRINT T
"#;
    assert_eq!(run(source), "        15\n");
}

#[test]
fn same_line_loops_run() {
    // Whole loop on one line (found by external review of the port).
    assert_eq!(
        run("10 FOR I=1 TO 3:PRINT I:NEXT\n20 PRINT \"DONE\";I\n"),
        "         1\n         2\n         3\nDONE4\n"
    );
    // Two nested loops on one line.
    assert_eq!(
        run("10 FOR I=1 TO 2:FOR J=1 TO 2:PRINT I;J:NEXT:NEXT\n"),
        "         11\n         12\n         21\n         22\n"
    );
    // Same-line WHILE and REPEAT.
    assert_eq!(
        run("10 K=0:WHILE K<3:K=K+1:PRINT \"W\";K:ENDWHILE:PRINT \"WDONE\"\n"),
        "W1\nW2\nW3\nWDONE\n"
    );
    assert_eq!(
        run("10 R=0:REPEAT:R=R+1:UNTIL R>=3:PRINT \"R=\";R\n"),
        "R=3\n"
    );
}

#[test]
fn goto_out_of_for_loop() {
    let source = r#"
10 FOR I=1 TO 5
20 IF I=3 THEN GOTO 50
30 NEXT
40 END
50 PRINT "jumped"
60 END
"#;
    assert_eq!(run(source), "jumped\n");
}

#[test]
fn then_line_number_is_goto() {
    let source = r#"
10 X=1
20 IF X THEN 50
30 PRINT "no"
40 END
50 PRINT "yes"
60 END
"#;
    assert_eq!(run(source), "yes\n");
}

#[test]
fn two_repeat_loops_on_one_line() {
    // The inner REPEAT must match the first UNTIL, not the outer.
    assert_eq!(
        run("10 A=0:REPEAT:A=A+1:B=0:REPEAT:B=B+1:UNTIL B=2:UNTIL A=2\n20 PRINT A;B\n"),
        "         22\n"
    );
    // Nested WHILEs on one line likewise.
    assert_eq!(
        run("10 A=0:WHILE A<2:A=A+1:B=0:WHILE B<3:B=B+1:ENDWHILE:ENDWHILE\n20 PRINT A;B\n"),
        "         23\n"
    );
}

#[test]
fn on_error_handler_same_line_end() {
    // Statements after ON ERROR on the same line belong to the
    // handler, including END (previously the program ended at
    // registration and printed nothing).
    assert_eq!(
        run("10 ON ERROR PRINT \"h\":END\n20 ERROR 1,\"x\"\n30 PRINT \"after\"\n"),
        "h\n"
    );
}

#[test]
fn otherwise_same_line_no_colon() {
    let source = r#"
10 FOR N=1 TO 2
20 CASE N OF
30 WHEN 1:PRINT "one"
40 OTHERWISE PRINT "other"
50 ENDCASE
60 NEXT
"#;
    assert_eq!(run(source), "one\nother\n");
}

#[test]
fn if_then_next_skips_iteration() {
    // BBC semantics (the Python reference rejects this with
    // Mistake; divergence is intentional per review).
    let source = r#"
10 FOR I=1 TO 3
20 IF I=2 THEN NEXT
30 PRINT I
40 NEXT
"#;
    assert_eq!(run(source), "         1\n         3\n");
}

#[test]
fn step_limit_is_opt_in_only() {
    // No cap by default: loops past the old 10M-statement ceiling
    // shape complete fine (kept small here for debug speed).
    assert_eq!(
        run("10 T=0:FOR I=1 TO 200000:T=T+1:NEXT:PRINT T\n"),
        "    200000\n"
    );
    // Embedders can still opt into the guardrail.
    let program =
        parse_program("10 T=0\n20 FOR I=1 TO 1000000\n30 T=T+1\n40 NEXT\n50 PRINT T\n").unwrap();
    let (_, result) = Runtime::new(&program, Vec::new())
        .with_step_limit(1000)
        .run_capturing();
    let error = result.unwrap_err();
    assert!(error.message.contains("Program step limit"), "{error}");
}

#[test]
fn deep_recursion_reports_no_room_not_crash() {
    // The interpreter is recursive over spans; without a depth cap
    // this aborts the host process with a stack overflow. Runs on
    // a big-stack thread (as the CLI does) so the cap is reached
    // (and reported as a BASIC error) well before the host stack.
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let program = parse_program(
                "10 X=FNf(1)\n20 PRINT X\n100 DEF FNf(N)\n110 =FNf(N+1)\n120 ENDFUNCTION\n",
            )
            .unwrap();
            Runtime::new(&program, Vec::new()).run_capturing()
        })
        .unwrap();
    let (_, result) = handle.join().unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.message, "No room");
    // GOSUB recursion is capped the same way.
    let program = parse_program(
        "10 D=0:GOSUB 100\n20 PRINT D\n30 END\n100 D=D+1\n110 GOSUB 100\n120 RETURN\n",
    )
    .unwrap();
    let (_, result) = Runtime::new(&program, Vec::new())
        .with_call_depth_limit(16)
        .run_capturing();
    assert_eq!(result.unwrap_err().message, "No room");
}

#[test]
fn def_same_line_body() {
    let source = r#"
10 PRINT FNf(1)
20 PRINT FNf(5)
30 END
100 DEF FNf(N) IF N<2 THEN =N ELSE =9
"#;
    assert_eq!(run(source), "         1\n         9\n");
}

#[test]
fn repl_store_list_run_and_immediate() {
    let mut session = Session::with_input(Vec::new());
    session.enter_line("10 X=21");
    session.enter_line("20 PRINT X*2");
    assert_eq!(session.take_output(), "");
    session.enter_line("LIST");
    assert_eq!(session.take_output(), "10 X=21\n20 PRINT X*2\n");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "        42\n");
    // Variables set by RUN persist for immediate statements.
    session.enter_line("PRINT X+1");
    assert_eq!(session.take_output(), "        22\n");
    // Bare number deletes the stored line.
    session.enter_line("10");
    session.enter_line("LIST");
    assert_eq!(session.take_output(), "20 PRINT X*2\n");
}

#[test]
fn repl_new_old_and_error_recovery() {
    let mut session = Session::with_input(Vec::new());
    session.enter_line("10 PRINT 1");
    session.enter_line("NEW");
    session.enter_line("LIST");
    assert_eq!(session.take_output(), "");
    session.enter_line("OLD");
    session.enter_line("LIST");
    assert_eq!(session.take_output(), "10 PRINT 1\n");
    // Errors are reported and the session continues.
    session.enter_line("PRINT 1/0");
    assert_eq!(session.take_output(), "\nDivision by zero\n");
    session.enter_line("PRINT \"alive\"");
    assert_eq!(session.take_output(), "alive\n");
    assert!(!session.is_quit());
    session.enter_line("QUIT");
    assert!(session.is_quit());
}

#[test]
fn repl_auto_and_renumber() {
    let mut session = Session::with_input(Vec::new());
    session.enter_line("AUTO");
    assert_eq!(session.take_output(), "AUTO 10,10\n");
    assert_eq!(session.prompt(), "AUTO 10> ");
    session.enter_line("GOTO 30");
    assert_eq!(session.prompt(), "AUTO 20> ");
    session.enter_line("PRINT \"bad\"");
    session.enter_line("PRINT \"ok\"");
    session.enter_line(".");
    assert_eq!(session.take_output(), "AUTO OFF\n");
    session.enter_line("RENUMBER 100,5");
    session.enter_line("LIST");
    assert_eq!(
        session.take_output(),
        "100 GOTO 110\n105 PRINT \"bad\"\n110 PRINT \"ok\"\n"
    );
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "ok\n");
}

#[test]
fn repl_trace_step_break() {
    let mut session = Session::with_input(vec![String::new(), String::new()]);
    session.enter_line("10 PRINT \"A\"");
    session.enter_line("20 PRINT \"B\"");
    session.enter_line("TRACE");
    assert_eq!(session.take_output(), "TRACE ON\n");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "[10] A\n[20] B\n");
    session.enter_line("TRACE OFF");
    assert_eq!(session.take_output(), "TRACE OFF\n");
    session.enter_line("BREAK 20");
    assert_eq!(session.take_output(), "");
    session.enter_line("BREAK");
    assert_eq!(session.take_output(), "Breakpoints: 20\n");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "A\n\nBreak at line 20\n");
    session.enter_line("UNBREAK 20");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "A\nB\n");
    session.enter_line("STEP ON");
    assert_eq!(session.take_output(), "STEP ON\n");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "[10] A\n[20] B\n");
    session.enter_line("STEP OFF");
    assert_eq!(session.take_output(), "STEP OFF\n");
}

#[test]
fn repl_edit_session() {
    let mut session = Session::with_input(vec![
        "PRINT \"NEW\"".to_string(),
        "L".to_string(),
        "D 20".to_string(),
        "Q".to_string(),
    ]);
    session.enter_line("10 PRINT \"HELLO\"");
    session.enter_line("20 PRINT \"TWO\"");
    session.enter_line("EDIT 10");
    assert_eq!(
        session.take_output(),
        "10 PRINT \"HELLO\"\nEDIT> EDIT> 10 PRINT \"NEW\"\n20 PRINT \"TWO\"\nEDIT> EDIT> "
    );
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "NEW\n");
}

#[cfg(feature = "std")]
#[test]
fn repl_key_command() {
    let mut session = Session::with_input(Vec::new());
    session.enter_line("*KEY 1,PRINT 42");
    assert_eq!(session.take_output(), "");
    session.enter_line("KEY 1");
    assert_eq!(session.take_output(), "        42\n");
    session.enter_line("KEY");
    assert_eq!(session.take_output(), "Keys: 1\n");
    session.enter_line("KEY 9");
    assert_eq!(session.take_output(), "Keys: 1\n");
}

#[cfg(feature = "std")]
#[test]
fn repl_star_commands() {
    let dir = std::env::temp_dir().join(format!("sophie_star_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exec_path = dir.join("exec.bas");
    std::fs::write(&exec_path, "PRINT 7\n").unwrap();
    let save_path = dir.join("saved.bas");
    let mut session = Session::with_input(Vec::new());
    session.enter_line("10 X=1");
    session.enter_line("RUN");
    assert_eq!(session.take_output(), "");
    session.enter_line("*FX");
    assert_eq!(session.take_output(), "");
    session.enter_line("*POINTER OFF");
    assert_eq!(session.take_output(), "");
    session.enter_line("*LVAR");
    assert_eq!(session.take_output(), "X\n");
    session.enter_line("*DELETE nosuchfile_xyz.txt");
    assert_eq!(session.take_output(), "No such file\n");
    session.enter_line("*RENUMBER");
    assert_eq!(session.take_output(), "Renumbered\n");
    session.enter_line(&format!("*EXEC {}", exec_path.display()));
    assert_eq!(session.take_output(), "         7\n");
    session.enter_line(&format!("SAVEO {}", save_path.display()));
    assert_eq!(session.take_output(), "");
    assert!(save_path.exists());
    session.enter_line("*CHDIR /nonexistent_dir_xyz");
    assert_eq!(session.take_output(), "No such directory\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "std")]
#[test]
fn repl_load_save_roundtrip() {
    let path = std::env::temp_dir().join(format!("sophie_repl_{}.bas", std::process::id()));
    let mut session = Session::with_input(Vec::new());
    session.enter_line("10 PRINT 7");
    session.enter_line("20 PRINT 8");
    session.enter_line(&format!("SAVE {}", path.display()));
    assert_eq!(session.take_output(), "");
    session.enter_line("NEW");
    session.enter_line(&format!("LOAD {}", path.display()));
    session.enter_line("LIST");
    assert_eq!(session.take_output(), "10 PRINT 7\n20 PRINT 8\n");
    let _ = std::fs::remove_file(path);
}

#[test]
fn oop_class_property_and_super() {
    let source = r#"
10 a=NEW(A)
20 a.p=5
30 PRINT a.p
40 PRINT a.m$()
50 PRINT a IS NOTHING
60 PRINT a IS a
70 END
100 CLASS B
110 FUNCTION m$()
120 = "B"
130 ENDFUNCTION
140 ENDCLASS
150 CLASS A INHERITS B
160 PRIVATE x
170 PROPERTY p
180 GET
190 = x+1
200 ENDGET
210 SET(v)
220 x=v*2
230 ENDSET
240 ENDPROPERTY
250 FUNCTION m$()
260 = SUPER.m$()+"A"
270 ENDFUNCTION
280 ENDCLASS
"#;
    assert_eq!(run(source), "        11\nBA\n         0\n        -1\n");
}

#[test]
fn events_raise_wait_and_count() {
    let source = r#"
10 ON EVENT 1 PROCshow(msg$)
20 RAISEEVENT 1,"READY"
30 PRINT EVENTCOUNT
40 WAIT
50 PRINT EVENTCOUNT
60 W=WAITNEXTEVENT()
70 RAISEEVENT 3,42
80 PRINT WAITNEXTEVENT();EVENTDATA
90 PRINT W
100 END
110 DEF PROCshow(m$)
120 PRINT m$
130 ENDPROC
"#;
    assert_eq!(
        run(source),
        "         1\nREADY\n         0\n         342\n         0\n"
    );
}

#[test]
fn graphics_plot_point_and_fill() {
    let source = r#"
10 MODE 1
20 CLG
30 MOVE 0,0
40 DRAW 10,10
50 PRINT POINT(5,5)
60 PRINT POINT(2,8)
70 END
"#;
    assert_eq!(run(source), "         3\n         0\n");
}

#[test]
fn while_and_repeat() {
    let source = r#"
10 W=0
20 WHILE W<3
30 W=W+1
40 ENDWHILE
50 R=0
60 REPEAT
70 R=R+1
80 UNTIL R>=3
90 PRINT W;R
"#;
    assert_eq!(run(source), "         33\n");
}

#[test]
fn goto_and_gosub() {
    let source = r#"
10 GOSUB 100
20 PRINT "back"
30 GOTO 200
100 PRINT "sub"
110 RETURN
200 PRINT "done"
"#;
    assert_eq!(run(source), "sub\nback\ndone\n");
}

#[test]
fn arrays() {
    let source = r#"
10 DIM A(3)
20 A(0)=10:A(3)=40
30 PRINT A(0);A(3)
"#;
    assert_eq!(run(source), "        1040\n");
}

#[test]
fn builtins() {
    let source = r#"
10 PRINT ABS(-3);INT(3.9);SGN(-2)
20 PRINT LEN("SOPHIE");LEFT$("SOPHIE",3);RIGHT$("BASIC",2)
30 PRINT MID$("BASIC",2,3);CHR$(65);ASC("A")
40 PRINT STR$(42);VAL("42");INSTR("HELLO","LL")
"#;
    assert_eq!(
        run(source),
        "         33-1\n         6SOPIC\nASIA65\n42423\n"
    );
}

#[test]
fn input_values() {
    let source = r#"
10 INPUT A
20 INPUT B$
30 PRINT A;B$
"#;
    let output = run_source(source, vec!["7".into(), "hello".into()]).unwrap();
    // Each physical line read is preceded by the "? " marker.
    assert_eq!(output, "? ?          7hello\n");
}

#[test]
fn private_counter_persists_across_calls() {
    let source = r#"
10 DEF PROC COUNT
20 PRIVATE X
30 X=X+1
40 PRINT X
50 ENDPROC
60 X=100
70 PROC COUNT
80 PROC COUNT
90 PRINT X
100 END
"#;
    assert_eq!(run(source), "         1\n         2\n       100\n");
}

#[test]
fn private_string_persists_across_calls() {
    let source = r#"
10 DEF PROC P
20 PRIVATE S$
30 IF S$="" THEN S$="HELLO"
40 PRINT S$
50 S$=S$+"!"
60 ENDPROC
70 PROC P
80 PROC P
90 END
"#;
    assert_eq!(run(source), "HELLO\nHELLO!\n");
}

#[test]
fn local_resets_each_call() {
    let source = r#"
10 X=100
20 PROCp
30 PROCp
40 PRINT "[";X;"]"
50 END
60 DEF PROCp
70 LOCAL X
80 X=X+1
90 PRINT X;
100 ENDPROC
"#;
    assert_eq!(run(source), "         1         1[100]\n");
}

#[test]
fn private_recursive_activation_shares_store() {
    let source = r#"
10 X=100
20 PROCp(2)
30 PROCp(0)
40 PRINT "[";X;"]"
50 END
60 DEF PROCp(V)
70 PRIVATE X
80 X=X+1
90 PRINT X;
100 IF V>0 THEN
110 PROCp(V-1)
120 ENDIF
130 ENDPROC
"#;
    assert_eq!(
        run(source),
        "         1         2         3         4[100]\n"
    );
}

#[test]
fn private_stores_are_per_definition() {
    let source = r#"
10 X=5
20 PROCa
30 PROCb
40 PRINT "[";X;"]"
50 END
60 DEF PROCa
70 PRIVATE X
80 X=11
90 ENDPROC
100 DEF PROCb
110 PRIVATE X
120 X=X+1
130 PRINT X;
140 ENDPROC
"#;
    assert_eq!(run(source), "         1[5]\n");
}

#[test]
fn console_io_queue_round_trip() {
    use sophie_basic::platform::ConsoleIO;
    use sophie_basic::runtime::{QueueConsole, Runtime};

    let mut console = QueueConsole::new(vec!["x".to_string()]);
    console.write(b"hi");
    assert_eq!(console.read_line(), Some("x".to_string()));
    assert_eq!(console.read_line(), None);
    assert_eq!(console.into_output(), "hi");

    let program = sophie_basic::parse_program("10 INPUT A\n20 PRINT A\n").unwrap();
    let runtime = Runtime::with_console(&program, QueueConsole::new(vec!["7".to_string()]));
    assert_eq!(runtime.run().unwrap(), "?          7\n");
}

#[test]
fn asm_and_call_6502() {
    let source = r#"
10 CPU 6502
20 C=P%
30 ASM
40 LDA #65
50 STA $1000
60 RTS
70 ENDASM
80 CALL C
90 PRINT ?&1000
100 END
"#;
    assert_eq!(run(source), "        65\n");
}

#[test]
fn asm_labels_branch_loop_6502() {
    let source = r#"
10 CPU 6502
20 C=P%
30 ASM
40 LDA #0
50 STA $1000
60 loop: INC $1000
70 LDA $1000
80 CMP #3
90 BNE loop
100 RTS
110 ENDASM
120 CALL C
130 PRINT ?&1000
140 END
"#;
    assert_eq!(run(source), "         3\n");
}

#[test]
fn usr_returns_accumulator_6502() {
    let source = r#"
10 CPU 6502
20 C=P%
30 ASM
40 LDA #7
50 RTS
60 ENDASM
70 PRINT USR(C)
80 END
"#;
    assert_eq!(run(source), "         7\n");
}

#[test]
fn cpu_statement_and_errors() {
    assert_eq!(run("10 CPU\n"), "CPU none\n");
    assert_eq!(run("10 CPU 6502\n20 CPU\n"), "CPU 6502\n");
    let bad = run_source("10 CPU 123\n", Vec::new()).unwrap_err();
    assert!(bad.message.contains("Bad CPU"), "{bad:?}");
    let no_cpu = run_source("10 ASM\n20 RTS\n30 ENDASM\n", Vec::new()).unwrap_err();
    assert!(no_cpu.message.contains("No CPU selected"), "{no_cpu:?}");
}

#[test]
fn asm_error_is_reported() {
    let source = r#"
10 CPU 6502
20 ASM
30 FOO
40 ENDASM
50 END
"#;
    let error = run_source(source, Vec::new()).unwrap_err();
    assert!(error.message.contains("bad operands for FOO"), "{error:?}");
}

#[test]
fn poke_and_peek_indirection() {
    let source = r#"
10 ?&4096=66
20 PRINT ?&4096
30 !&4100=305419896
40 PRINT !&4100
50 END
"#;
    assert_eq!(run(source), "        66\n 305419896\n");
}

#[test]
fn asm_and_call_z80() {
    let source = r#"
10 CPU Z80
20 C=P%
30 ASM
40 LD A,65
50 LD ($1000),A
60 RET
70 ENDASM
80 CALL C
90 PRINT ?&1000
100 END
"#;
    assert_eq!(run(source), "        65\n");
}

#[test]
fn asm_labels_loop_z80() {
    let source = r#"
10 CPU Z80
20 C=P%
30 ASM
40 LD A,0
50 LD (0x1000),A
60 loop: INC A
70 LD (0x1000),A
80 CP 3
90 JR NZ,loop
100 RET
110 ENDASM
120 CALL C
130 PRINT ?&1000
140 PRINT USR(C)
150 END
"#;
    assert_eq!(run(source), "         3\n         3\n");
}

#[test]
fn cpu_z80_statement() {
    assert_eq!(run("10 CPU Z80\n20 CPU\n"), "CPU Z80\n");
    assert_eq!(run("10 CPU ?\n"), "CPUs: 6502 8086 ARMv1 ARMv2 ARMv3 Z80\n");
}

#[test]
fn asm_and_call_8086() {
    let source = r#"
10 CPU 8086
20 C=P%
30 ASM
40 MOV AX,65
50 MOV [0x1000],AX
60 HLT
70 ENDASM
80 CALL C
90 PRINT ?&1000
100 PRINT USR(C)
110 END
"#;
    assert_eq!(run(source), "        65\n        65\n");
}

#[test]
fn cpu_8086_statement() {
    assert_eq!(run("10 CPU 8086\n20 CPU\n"), "CPU 8086\n");
    assert_eq!(run("10 CPU ?\n"), "CPUs: 6502 8086 ARMv1 ARMv2 ARMv3 Z80\n");
}

#[test]
fn asm_and_call_arm() {
    let source = r#"
10 CPU ARM3
20 C=P%
30 ASM
40 MOV R1,#0x1000
50 MOV R0,#65
60 STR R0,[R1]
70 MOV PC,LR
80 ENDASM
90 CALL C
100 PRINT ?&1000
110 PRINT USR(C)
120 END
"#;
    assert_eq!(run(source), "        65\n        65\n");
}

#[test]
fn cpu_arm_statement() {
    assert_eq!(run("10 CPU ARMv3\n20 CPU\n"), "CPU ARMv3\n");
    assert_eq!(run("10 CPU ARM1\n20 CPU\n"), "CPU ARMv1\n");
    assert_eq!(run("10 CPU ARM2\n20 CPU\n"), "CPU ARMv2\n");
    assert!(run_source("10 CPU ARM\n", Vec::new()).is_err());
}

#[test]
fn reports_errors_with_line() {
    let error = run_source("10 PRINT 1/0\n", Vec::new()).unwrap_err();
    assert_eq!(error.line, Some(10));
    assert!(error.message.contains("Division by zero"));
}

#[test]
fn unnumbered_lines_get_numbers() {
    assert_eq!(run("PRINT 1\nPRINT 2\n"), "         1\n         2\n");
}

#[test]
fn block_if_else_endif() {
    let source = r#"
10 X=2
20 IF X=1 THEN
30 PRINT "one"
40 ELSE
50 PRINT "other"
60 ENDIF
70 IF X=2 THEN
80 PRINT "two"
90 ENDIF
"#;
    assert_eq!(run(source), "other\ntwo\n");
}

#[test]
fn proc_and_fn_definitions() {
    let source = r#"
10 PROCSHOW(42)
20 PRINT FNADD(40,2)
30 END
100 DEF PROCSHOW(X)
110 PRINT "P=";X
120 ENDPROC
200 DEF FNADD(A,B)
210 =A+B
220 ENDPROC
"#;
    assert_eq!(run(source), "P=42\n        42\n");
}

#[test]
fn inline_fn_definition() {
    let source = r#"
10 DEF FNDOUBLE(X)=X*2
20 PRINT FNDOUBLE(21)
"#;
    assert_eq!(run(source), "        42\n");
}

#[test]
fn data_read_and_restore() {
    let source = r#"
10 DATA "alpha",42
20 READ A$,N
30 RESTORE
40 READ B$
50 PRINT A$;N;B$
"#;
    assert_eq!(run(source), "alpha42alpha\n");
}

#[test]
fn names_are_case_insensitive() {
    assert_eq!(
        run("10 a=1\n20 PRINT A\n30 s$=\"OK\"\n40 PRINT S$\n"),
        "         1\nOK\n"
    );
}

#[test]
fn case_when_ranges_and_compare() {
    let source = r#"
10 X=5
20 CASE X OF
30 WHEN 1: PRINT "one"
40 WHEN 2 TO 4: PRINT "mid"
50 WHEN >4: PRINT "high"
60 OTHERWISE: PRINT "other"
70 ENDCASE
"#;
    assert_eq!(run(source), "high\n");
}

#[test]
fn case_otherwise() {
    let source = r#"
10 CASE 9 OF
20 WHEN 1: PRINT "one"
30 OTHERWISE: PRINT "other"
40 ENDCASE
"#;
    assert_eq!(run(source), "other\n");
}

#[test]
fn swap_and_local() {
    let source = r#"
10 G=1
20 PROCLOC
30 PRINT G
40 A=2:B=3:SWAP A,B:PRINT A;B
50 PRINT EVAL("1+2*3")
60 END
100 DEF PROCLOC
110 LOCAL G
120 G=7
130 PRINT G
140 ENDPROC
"#;
    assert_eq!(
        run(source),
        "         7\n         1\n         32\n         7\n"
    );
}

#[test]
fn on_error_goto_sets_err_erl_report() {
    let source = r#"
10 ON ERROR GOTO 100
20 ERROR 42,"boom"
30 PRINT "NOT REACHED"
40 END
100 PRINT "CAUGHT";ERR;ERL;REPORT$
110 ON ERROR OFF
120 PRINT "OK"
"#;
    assert_eq!(run(source), "CAUGHT4220boom\nOK\n");
}

#[test]
fn on_error_print_runs_once_and_stops() {
    let source = r#"
10 ON ERROR PRINT "caught"
20 ERROR 1,"x"
30 PRINT "NOT REACHED"
"#;
    assert_eq!(run(source), "caught\n");
}

#[test]
fn on_error_local_goto_leaves_proc() {
    let source = r#"
10 PROCP
20 PRINT "AFTER"
30 END
100 DEF PROCP
110 ON ERROR LOCAL GOTO 200
120 ERROR 5,"X"
130 ENDPROC
200 PRINT "MAIN"
210 END
"#;
    assert_eq!(run(source), "MAIN\n");
}

#[test]
fn on_error_local_restores_global_handler() {
    let source = r#"
10 ON ERROR GOTO 200
20 PROCP
30 PRINT "AFTER"
40 ERROR 9,"Y"
50 END
100 DEF PROCP
110 ON ERROR LOCAL PRINT "LOCAL ";ERR
120 ERROR 5,"X"
130 ENDPROC
200 PRINT "GLOBAL ";ERR
210 END
"#;
    assert_eq!(run(source), "LOCAL 5\nAFTER\nGLOBAL 9\n");
}

#[test]
fn on_error_local_print_returns_from_proc() {
    let source = r#"
10 PROCP
20 PRINT "AFTER"
30 END
100 DEF PROCP
110 ON ERROR LOCAL PRINT "L";ERR
120 ERROR 5,"X"
130 PRINT "NO"
140 ENDPROC
"#;
    assert_eq!(run(source), "L5\nAFTER\n");
}

#[test]
fn local_error_statement_preserves_global_handler() {
    let source = r#"
10 ON ERROR GOTO 200
20 PROCP
30 ERROR 9,"Y"
40 END
100 DEF PROCP
110 LOCAL ERROR
120 ON ERROR LOCAL PRINT "L";ERR
130 ERROR 5,"X"
140 ENDPROC
200 PRINT "G";ERR
210 END
"#;
    assert_eq!(run(source), "L5\nG9\n");
}

#[test]
fn restore_error_restores_previous_handler() {
    let source = r#"
10 ON ERROR GOTO 200
20 ON ERROR GOTO 300
30 RESTORE ERROR
40 ERROR 5,"X"
50 END
200 PRINT "FIRST"
210 END
300 PRINT "SECOND"
310 END
"#;
    assert_eq!(run(source), "FIRST\n");
}

#[test]
fn float_print_uses_g9_formatting() {
    // Differential-verified against the original Python interpreter:
    // default @% is G9 (9 significant digits, BBC exponent style).
    assert_eq!(
        run("10 PRINT 1/3\n20 PRINT 0.1\n30 PRINT 123456.789\n40 PRINT 1E12\n50 PRINT 0.00001\n"),
        "0.333333333\n       0.1\n123456.789\n      1E12\n      1E-5\n"
    );
}

#[test]
fn at_pct_controls_print_and_str_dollar() {
    let source = r#"
10 PRINT @%
20 @%=67850
30 PRINT 1/3
40 PRINT STR$(1/3)
50 @%=16845066
60 PRINT STR$(1/3)
70 @%=131594
80 PRINT 1/3
90 END
"#;
    // E-format via @%, STR$ plain until byte 3 of @% is set, then F2.
    assert_eq!(
        run(source),
        "      2314\n3.33333333E-1\n0.333333333\n3.33333333E-1\n      0.33\n"
    );
}

#[test]
fn non_finite_numbers_are_number_too_big() {
    let error = run_source("10 PRINT 1e308*10\n", Vec::new()).unwrap_err();
    assert_eq!(error.line, Some(10));
    assert!(
        error.message.contains("Number too big"),
        "{}",
        error.message
    );
}

#[test]
fn unhandled_error_has_line() {
    let error = run_source("10 ERROR 7,\"bad\"\n", Vec::new()).unwrap_err();
    assert_eq!(error.line, Some(10));
    assert_eq!(error.code, Some(7));
    assert!(error.message.contains("bad"));
}

#[test]
fn explicit_return_output_parameter() {
    let source = r#"
10 PROCSET(1, RETURN B)
20 PRINT B
30 END
100 DEF PROCSET(X, RETURN Y)
110 Y=X+1
120 ENDPROC
"#;
    assert_eq!(run(source), "         2\n");
}

#[test]
fn implicit_return_output_parameter() {
    let source = r#"
10 A=1
20 PROCINC(A)
30 PRINT A
40 END
100 DEF PROCINC(RETURN X)
110 X=X+1
120 ENDPROC
"#;
    assert_eq!(run(source), "         2\n");
}

#[test]
fn exit_loops_and_proc() {
    let source = r#"
10 T=0
20 FOR I=1 TO 10
30 T=T+1
40 EXIT FOR
50 NEXT I
60 W=0
70 WHILE 1
80 W=W+1
90 EXIT WHILE
100 ENDWHILE
110 R=0
120 REPEAT
130 R=R+1
140 EXIT REPEAT
150 UNTIL 0
160 PROCEXIT
170 PRINT T;W;R
180 END
200 DEF PROCEXIT
210 EXIT PROC
220 PRINT "NOT"
230 ENDPROC
"#;
    assert_eq!(run(source), "         111\n");
}

#[test]
fn array_element_swap_numeric_and_string() {
    let source = r#"
10 DIM A(1),B(1)
20 A(1)=1
30 B(1)=2
40 SWAP A(1),B(1)
50 DIM S$(1),T$(1)
60 S$(1)="X"
70 T$(1)="Y"
80 SWAP S$(1),T$(1)
90 PRINT A(1);B(1);S$(1);T$(1)
100 END
"#;
    let out = run(source);
    // Numeric first-field width pads output; inspect trimmed output.
    assert!(out.contains("2") && out.contains("1"));
    assert!(out.trim_end().ends_with("YX"), "{out:?}");
    // Conditional numeric + string ordering: output contains numeric 2,1 then Y,X.
    assert!(out.replace(' ', "").contains("21YX"), "{out:?}");
}

#[cfg(feature = "std")]
#[test]
fn call_depth_is_configurable() {
    use sophie_basic::runtime::{run_file_with_console_depth, QueueConsole};
    let dir = std::env::temp_dir().join(format!("sophie_depth_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("deep.bas");
    std::fs::write(
        &file,
        "10 PRINT FNd(600)\n20 END\n30 DEF FNd(N)\n40 IF N=0 THEN =0\n50 =1+FNd(N-1)\n",
    )
    .unwrap();
    let path = file.to_str().unwrap();
    // 600 levels need a raised cap; the default (512) reports No room.
    let worker = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn({
            let path = path.to_string();
            move || {
                let (_, error) =
                    run_file_with_console_depth(&path, QueueConsole::new(Vec::new()), 512);
                assert_eq!(error.unwrap().message, "No room");
                let (output, error) =
                    run_file_with_console_depth(&path, QueueConsole::new(Vec::new()), 1_000);
                assert!(error.is_none(), "{error:?}");
                assert_eq!(output.trim(), "600");
            }
        })
        .unwrap();
    worker.join().unwrap();
}

#[test]
fn print_spc() {
    let output = sophie_basic::run_source(
        "10 PRINT \"a\";SPC(3);\"b\";SPC(0);\"c\"\n20 N=2:PRINT SPC(N);\"x\"",
        Vec::new(),
    )
    .unwrap();
    assert_eq!(output, "a   bc\n  x\n");
}
