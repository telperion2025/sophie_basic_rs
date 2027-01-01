// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! CHAIN: from a program (as on the BBC Micro) and at the prompt (as in
//! the Python reference's shell).
#![cfg(feature = "std")]

use std::fs;

use sophie_basic::runtime::{run_file_capturing, QueueConsole, Session};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sophie_chain_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn chain_from_a_proc_keeps_resident_integers_only() {
    let dir = temp_dir("proc");
    let two = dir.join("two.bas");
    fs::write(
        &two,
        "10 PRINT \"two \";A%\n20 ON ERROR PRINT \"cleared: \";REPORT$:END\n30 PRINT B\n",
    )
    .unwrap();
    let one = dir.join("one.bas");
    fs::write(
        &one,
        format!(
            "10 A%=7:B=3:PRINT \"one \";A%;B\n20 PROCgo\n30 PRINT \"not reached\"\n\
             40 DEF PROCgo:CHAIN \"{}\"\n",
            two.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let (output, error) = run_file_capturing(one.to_str().unwrap(), Vec::new());
    assert!(error.is_none(), "{error:?}");
    assert_eq!(output, "one 73\ntwo 7\ncleared: No such variable\n");
}

#[test]
fn chain_to_a_missing_file_is_an_error() {
    let dir = temp_dir("missing");
    let one = dir.join("one.bas");
    fs::write(&one, "10 PRINT \"before\"\n20 CHAIN \"no-such-file.bas\"\n").unwrap();
    let (output, error) = run_file_capturing(one.to_str().unwrap(), Vec::new());
    assert_eq!(output, "before\n");
    assert!(error.unwrap().message.starts_with("Cannot load"));
}

#[test]
fn chain_at_the_prompt_loads_and_runs() {
    let dir = temp_dir("prompt");
    let two = dir.join("two.bas");
    fs::write(&two, "10 PRINT \"chained \";A%\n").unwrap();
    let mut session = Session::new(QueueConsole::new(Vec::new()));
    session.enter_line("A%=5");
    session.enter_line(&format!("CHAIN \"{}\"", two.display()));
    session.enter_line("LIST");
    let output = session.take_output();
    assert!(output.contains("chained 5"), "{output:?}");
    assert!(output.contains("10 PRINT \"chained \";A%"), "{output:?}");
}
