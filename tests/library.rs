use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sophie_basic::run_file_with_input;

#[test]
fn library_files_merge_into_the_program() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sophie_rust_lib_{stamp}"));
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.bas");
    let main = dir.join("main.bas");
    fs::write(&lib, "100 PRINT \"LIB\":RETURN\n").unwrap();
    fs::write(
        &main,
        "10 LIBRARY \"lib.bas\"\n20 GOSUB 100\n30 PRINT \"DONE\"\n40 END\n",
    )
    .unwrap();
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(output, "LIB\nDONE\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn use_namespaces_procedures() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sophie_rust_use_{stamp}"));
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.bas");
    let main = dir.join("main.bas");
    fs::write(
        &lib,
        "100 DEF PROCGREET(S$)\n110 PRINT \"HELLO \";S$\n120 ENDPROC\n",
    )
    .unwrap();
    fs::write(
        &main,
        "10 USE \"lib.bas\" AS g\n20 g.GREET(\"x\")\n30 END\n",
    )
    .unwrap();
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(output, "HELLO x\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn library_statement_without_loader_is_an_error() {
    let error = sophie_basic::run_source("10 LIBRARY \"x.bas\"\n", Vec::new()).unwrap_err();
    assert!(error.message.contains("file loader"));
}
